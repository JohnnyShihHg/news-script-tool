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

  let cutShuttleSeq = 0;
  let cutFollowSeq = 0;
  let cutRevCleanup = null;
  let cutKeyKDown = false;
  let cutSlowHoldDir = 0;
  let cutSlowHoldTimer = null;

  function cutClearSlowHold() {
    if (cutSlowHoldTimer) {
      clearTimeout(cutSlowHoldTimer);
      cutSlowHoldTimer = null;
    }
    cutSlowHoldDir = 0;
  }

  function cutCancelReverse() {
    cutShuttleSeq += 1;
    if (cutRevCleanup) {
      cutRevCleanup();
      cutRevCleanup = null;
    }
  }

  function renderCutShuttleUi() {
    const rate = S.cutShuttle?.rate || 0;
    const playBtn = el("cutPlayBtn");
    if (playBtn) {
      playBtn.textContent = rate !== 0 ? "❚❚" : "▶";
      playBtn.classList.toggle("active", rate === 1);
    }
    const revBtn = el("cutRevBtn");
    if (revBtn) revBtn.classList.toggle("active", rate < 0);
    const fwdBtn = el("cutFwdBtn");
    if (fwdBtn) fwdBtn.classList.toggle("active", rate > 1 || (rate > 0 && S.cutShuttle.mode === "slow"));
    const badge = el("cutSpeedBadge");
    if (badge) {
      const b = L.cutShuttleBadge(S.cutShuttle, { buffering: S.cutShuttleBuffering });
      badge.className = `cut-speed cut-speed-${b.kind}${b.buffering ? " buffering" : ""}${b.visible ? "" : " hidden"}`;
      badge.textContent = b.text;
    }
  }

  function cutStopShuttle({ confirmFrame = true } = {}) {
    cutCancelReverse();
    cutFollowSeq += 1;
    const wasRate = S.cutShuttle?.rate || 0;
    S.cutShuttle = L.cutShuttleInitial();
    S.cutShuttleBuffering = false;
    S.cutStopAtOut = false;
    const video = el("cutVideo");
    if (video) {
      if (!video.paused) video.pause();
      video.playbackRate = 1;
      video.muted = false;
      if (confirmFrame && wasRate !== 0 && S.cutEdit && S.cutPlayer === "preview" && S.cutPv?.ready) {
        const got = L.cutFrameOfSeekTime(S.cutPv.map, video.currentTime);
        S.cutEdit = L.cutSetHead(S.cutEdit, got);
        S.cutShownFrame = null;
        cutSeekHead();
      }
    }
    renderCutShuttleUi();
  }

  function resetCutTimeline() {
    cutClearSlowHold();
    cutKeyKDown = false;
    cutStopShuttle({ confirmFrame: false });
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = null;
    S.cutEdit = null;
    S.cutEditKey = "";
    S.cutSubmitted = null;
    S.cutMediaSeq += 1;
    S.cutPv = null;
    S.cutThumbs = null;
    S.cutShownFrame = null;
    S.cutStopAtOut = false;
  }

  function syncCutEditForRecord(rec) {
    const editKey = L.cutEditKeyOf(S.cutSelected, rec);
    if (L.cutShouldPreserveEdit({
      edit: S.cutEdit,
      editKey: S.cutEditKey,
      slug: S.cutSelected,
      nextKey: editKey,
      submitted: S.cutSubmitted,
      activeInteraction: Boolean(S.cutDrag || (S.cutShuttle?.rate || 0) !== 0),
    })) {
      return false;
    }
    cutClearSlowHold();
    cutKeyKDown = false;
    cutStopShuttle({ confirmFrame: false });
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = null;
    S.cutEditKey = editKey;
    S.cutSubmitted = null;
    S.cutEdit = L.cutEditForRecord(rec);
    S.cutPlayer = rec.output && !S.cutEdit?.rough ? "product" : "preview";
    S.cutPv = null;
    S.cutThumbs = null;
    S.cutShownFrame = null;
    S.cutStopAtOut = false;
    if (S.cutEdit) cutLoadMedia();
    return true;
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
    if (S.cutPlayer === "preview") cutStopShuttle({ confirmFrame: false });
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
          url: `${convertFileSrc(`${r.dir}\\${it.file}`, "cutvideo")}?t=${token}`,
          f: Math.round((it.t - edit.origin) / L.CUT_FRAME),
        }));
        S.cutThumbs = {
          token,
          items,
          clampedTo: Number.isFinite(r.clamped_to) ? r.clamped_to : null,
        };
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
        const clampedTo = Number.isFinite(r.clamped_to) ? r.clamped_to : null;
        S.cutPv = {
          token,
          url: `${convertFileSrc(r.out, "cutvideo")}?t=${token}`,
          map,
          ready: false,
          shots: [],
          wave: "",
          source: r.source || "",
          clampedTo,
          clampedClock: r.clamped_clock || "",
          clampedNotice: r.clamped_notice || "",
        };
        if (clampedTo !== null && map.frames > 0 && S.cutEdit.head >= map.offset + map.frames) {
          S.cutEdit = L.cutSetHead(S.cutEdit, Math.max(map.offset, map.offset + map.frames - 1));
        }
        if (S.cutPlayer === "preview") cutUsePreview();
        renderCutTimeline();
        const slug = S.cutSelected;
        invoke("cut_marks", { clip: r.out })
          .then((m) => {
            if (S.cutPv?.token !== token) return;
            S.cutPv.shots = (m.cuts || []).map((c) => c + map.offset);
            S.cutPv.wave = m.wave ? `${convertFileSrc(m.wave, "cutvideo")}?t=${token}` : "";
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
    cutStopShuttle({ confirmFrame: false });
    const video = el("cutVideo");
    if (!rec.output) S.cutPlayer = "preview";
    if (S.cutPlayer === "product" && rec.output) {
      const nextSrc = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
      video.dataset.productSrc = nextSrc;
      video.src = nextSrc;
    }
    if (L.cutShouldReattachPreview({ player: S.cutPlayer, pv: S.cutPv, mediaSeq: S.cutMediaSeq })) cutUsePreview();
    video.addEventListener("timeupdate", () => {
      if (S.cutPlayer !== "product" || !S.cutEdit || S.cutDrag || S.cutShuttle.rate !== 0) return;
      const prevZoom = S.cutEdit.zoom;
      const curRec = S.cutDay.state[S.cutSelected];
      S.cutEdit = L.cutSetHead(S.cutEdit, L.cutProductHeadFrame(S.cutEdit, curRec, video.currentTime));
      renderCutPlayhead(prevZoom);
    });
    video.addEventListener("play", () => {
      if (!(S.cutShuttle.rate > 0)) {
        S.cutShuttle = { rate: video.playbackRate || 1, mode: "shuttle" };
      }
      S.cutShuttleBuffering = false;
      renderCutShuttleUi();
      cutFollowPlayback(video);
    });
    video.addEventListener("pause", () => {
      if (S.cutShuttle.rate > 0) {
        cutFollowSeq += 1;
        S.cutShuttle = L.cutShuttleInitial();
        S.cutShuttleBuffering = false;
        S.cutStopAtOut = false;
        video.playbackRate = 1;
        video.muted = false;
        renderCutShuttleUi();
      }
    });
    video.addEventListener("ended", () => {
      cutStopShuttle({ confirmFrame: false });
    });
    video.addEventListener("waiting", () => {
      if (S.cutShuttle.rate > 0) {
        S.cutShuttleBuffering = true;
        renderCutShuttleUi();
      }
    });
    video.addEventListener("playing", () => {
      if (S.cutShuttleBuffering) {
        S.cutShuttleBuffering = false;
        renderCutShuttleUi();
      }
    });
    const toggle = () => cutShuttleCommand("toggle");
    video.addEventListener("click", toggle);
    el("cutPlayBtn").addEventListener("click", () => {
      toggle();
      el("cutTl")?.focus({ preventScroll: true });
    });
    el("cutRevBtn")?.addEventListener("click", () => {
      cutShuttleCommand("rev");
      el("cutTl")?.focus({ preventScroll: true });
    });
    el("cutFwdBtn")?.addEventListener("click", () => {
      cutShuttleCommand("fwd");
      el("cutTl")?.focus({ preventScroll: true });
    });
    el("cutShowProductBtn").addEventListener("click", () => {
      const curRec = S.cutDay.state[S.cutSelected];
      if (curRec) cutUseProduct(curRec);
    });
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
      const curRec = S.cutDay.state[S.cutSelected];
      const resetEdit = L.cutEditForRecord(curRec);
      if (!resetEdit) {
        S.cutEdit = { ...S.cutEdit, inF: S.cutEdit.baseIn, outF: S.cutEdit.baseOut, sel: "" };
        S.cutSubmitted = null;
        renderCutTimeline();
        return;
      }
      const needReload =
        resetEdit.origin !== S.cutEdit.origin ||
        resetEdit.baseOut !== S.cutEdit.baseOut ||
        resetEdit.view.a !== S.cutEdit.view.a ||
        resetEdit.view.b !== S.cutEdit.view.b ||
        Boolean(resetEdit.rough) !== Boolean(S.cutEdit.rough);
      S.cutEdit = resetEdit;
      S.cutEditKey = L.cutEditKeyOf(S.cutSelected, curRec);
      S.cutSubmitted = null;
      if (needReload) {
        S.cutPlayer = curRec?.output && !resetEdit.rough ? "product" : "preview";
        S.cutPv = null;
        S.cutThumbs = null;
        S.cutShownFrame = null;
        S.cutStopAtOut = false;
        if (S.cutPlayer === "product" && curRec?.output) cutUseProduct(curRec);
        cutLoadMedia();
      }
      renderCutTimeline();
    });
    el("cutWidenBtn").addEventListener("click", () => {
      if (!L.cutCanWiden(S.cutEdit)) return;
      S.cutEdit = L.cutWiden(S.cutEdit);
      cutLoadMedia();
      renderCutTimeline();
    });
    const gotoTime = () => {
      const curRec = S.cutDay.state[S.cutSelected];
      const t = L.cutResolveGotoClock(el("cutGotoTime").value, curRec, S.cutEdit);
      if (t === null) {
        el("cutActionNote").textContent = "⚠ 時間格式看不懂，請輸入 13:22:16";
        return;
      }
      cutStopShuttle({ confirmFrame: false });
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
      cutStopShuttle({ confirmFrame: false });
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

  function cutApplyShuttle(nextState) {
    const video = el("cutVideo");
    if (!video || !S.cutEdit) {
      cutStopShuttle({ confirmFrame: false });
      return;
    }
    if (!nextState || !nextState.rate) {
      cutStopShuttle({ confirmFrame: true });
      return;
    }
    if (S.cutPlayer === "preview" && !S.cutPv?.ready) {
      cutStopShuttle({ confirmFrame: false });
      return;
    }
    if (S.cutPlayer === "product" && !video.src) {
      cutStopShuttle({ confirmFrame: false });
      return;
    }

    if (nextState.rate > 0) {
      cutCancelReverse();
      if (S.cutPlayer === "preview" && S.cutPv?.map && S.cutEdit.head >= S.cutPv.map.offset + S.cutPv.map.frames - 1) {
        cutStopShuttle({ confirmFrame: false });
        return;
      }
      const wasForward = !video.paused && S.cutShuttle.rate > 0;
      if (!wasForward) {
        S.cutStopAtOut = L.cutShouldStopAtOut(S.cutEdit, S.cutPlayer);
      }
      S.cutShuttle = nextState;
      S.cutShuttleBuffering = video.readyState < 3;
      video.playbackRate = nextState.rate;
      video.muted = L.cutShuttleShouldMute(nextState.rate);
      renderCutShuttleUi();
      if (video.paused) {
        const playSeq = ++cutShuttleSeq;
        video.play().catch((err) => {
          // 快速 L → K 或 L → J 切方向時，前一次 play() 會以 AbortError 中斷，屬正常取消。
          if (err?.name === "AbortError" || playSeq !== cutShuttleSeq || !(S.cutShuttle.rate > 0)) return;
          cutStopShuttle({ confirmFrame: false });
          const note = el("cutActionNote");
          if (note) note.textContent = `⚠ 播不了：${err}`;
        });
      } else {
        cutFollowPlayback(video);
      }
      return;
    }

    // 倒轉播放（Chromium 不支援負數 playbackRate，採 seek-gated + stall-clamped 單調時鐘驅動）
    const minTime = S.cutPlayer === "preview" && S.cutPv?.map ? (L.cutSeekTime(S.cutPv.map, S.cutPv.map.offset) ?? 0) : 0;
    if (video.readyState >= 1 && video.currentTime <= minTime + L.CUT_FRAME * 0.1) {
      cutStopShuttle({ confirmFrame: false });
      return;
    }
    cutFollowSeq += 1;
    S.cutShuttle = nextState;
    S.cutStopAtOut = false;
    video.muted = true;
    video.playbackRate = 1;
    if (!video.paused) video.pause();
    renderCutShuttleUi();
    if (!cutRevCleanup) cutStartReverseLoop(video);
  }

  function cutShuttleCommand(cmd) {
    const next = L.cutShuttleNext(S.cutShuttle, cmd);
    cutApplyShuttle(next);
  }

  function cutStartReverseLoop(video) {
    cutCancelReverse();
    const seq = ++cutShuttleSeq;
    let rafId = 0;
    let seekTimer = 0;
    let seeking = false;
    let seekedFn = null;
    let lastWall = performance.now();
    let carrySec = 0;

    const cleanup = () => {
      if (rafId) cancelAnimationFrame(rafId);
      if (seekTimer) clearTimeout(seekTimer);
      if (seekedFn) video.removeEventListener("seeked", seekedFn);
      rafId = 0;
      seekTimer = 0;
      seekedFn = null;
      seeking = false;
    };
    cutRevCleanup = cleanup;

    const bounds = () => {
      if (S.cutPlayer === "preview" && S.cutPv?.map) {
        const map = S.cutPv.map;
        const minT = L.cutSeekTime(map, map.offset);
        return { minTime: minT === null ? 0 : minT, map };
      }
      return { minTime: 0, map: null };
    };

    const syncHeadFromVideo = (t, map) => {
      if (!S.cutEdit) return;
      const prevZoom = S.cutEdit.zoom;
      if (map) {
        const got = L.cutFrameOfSeekTime(map, t);
        S.cutEdit = L.cutSetHead(S.cutEdit, got);
        S.cutShownFrame = { want: S.cutEdit.head, got: S.cutEdit.head };
      } else {
        const curRec = S.cutDay.state[S.cutSelected];
        const got = L.cutProductHeadFrame(S.cutEdit, curRec, t);
        S.cutEdit = L.cutSetHead(S.cutEdit, got);
      }
      renderCutPlayhead(prevZoom);
    };

    const schedule = () => {
      if (seq !== cutShuttleSeq || !(S.cutShuttle.rate < 0)) return;
      rafId = requestAnimationFrame(tick);
    };

    const tick = (now) => {
      rafId = 0;
      if (seq !== cutShuttleSeq || !(S.cutShuttle.rate < 0) || !S.cutEdit) return;
      if (seeking) return;
      if (S.cutDrag) {
        lastWall = now;
        carrySec = 0;
        schedule();
        return;
      }
      if (video.readyState < 2) {
        if (!S.cutShuttleBuffering) {
          S.cutShuttleBuffering = true;
          renderCutShuttleUi();
        }
        lastWall = now;
        schedule();
        return;
      }
      if (S.cutShuttleBuffering) {
        S.cutShuttleBuffering = false;
        renderCutShuttleUi();
      }
      const elapsedSec = (now - lastWall) / 1000;
      lastWall = now;
      const { minTime, map } = bounds();
      const curTime = map ? (L.cutSeekTime(map, S.cutEdit.head) ?? video.currentTime) : video.currentTime;
      const step = L.cutReverseStep({
        currentTime: curTime,
        minTime,
        rate: S.cutShuttle.rate,
        elapsedSec,
        carrySec,
      });
      carrySec = step.carrySec;
      if (!step.shouldSeek) {
        if (step.reachedStart) {
          cutStopShuttle({ confirmFrame: true });
          return;
        }
        schedule();
        return;
      }
      let targetTime = step.targetTime;
      if (map) {
        const targetF = L.cutFrameOfSeekTime(map, targetTime);
        const snapped = L.cutSeekTime(map, targetF);
        if (snapped !== null) targetTime = snapped;
      }
      if (Math.abs(video.currentTime - targetTime) < 1e-4) {
        syncHeadFromVideo(targetTime, map);
        if (step.reachedStart) {
          cutStopShuttle({ confirmFrame: true });
          return;
        }
        schedule();
        return;
      }
      seeking = true;
      const finishSeek = () => {
        if (seekTimer) {
          clearTimeout(seekTimer);
          seekTimer = 0;
        }
        if (seekedFn) {
          video.removeEventListener("seeked", seekedFn);
          seekedFn = null;
        }
        seeking = false;
        if (seq !== cutShuttleSeq || !(S.cutShuttle.rate < 0)) return;
        if (S.cutShuttleBuffering) {
          S.cutShuttleBuffering = false;
          renderCutShuttleUi();
        }
        syncHeadFromVideo(video.currentTime, map);
        if (step.reachedStart) {
          cutStopShuttle({ confirmFrame: true });
          return;
        }
        schedule();
      };
      seekedFn = finishSeek;
      video.addEventListener("seeked", finishSeek, { once: true });
      seekTimer = setTimeout(() => {
        seekTimer = 0;
        if (seq !== cutShuttleSeq || !seeking) return;
        if (video.seeking) {
          S.cutShuttleBuffering = true;
          renderCutShuttleUi();
        } else {
          finishSeek();
        }
      }, 350);
      video.currentTime = targetTime;
    };

    schedule();
  }

  /** 按住 K 點按 J／L 時逐格微調（維持目前成品／ch04 來源，不強制切換）。 */
  function cutStepSingleFrame(dir) {
    cutStopShuttle({ confirmFrame: false });
    const video = el("cutVideo");
    if (!S.cutEdit || !video) return;
    if (S.cutPlayer === "preview") {
      S.cutEdit = L.cutSetHead(S.cutEdit, S.cutEdit.head + (dir < 0 ? -1 : 1));
      cutSeekHead();
      renderCutTimeline();
      return;
    }
    const step = L.cutProductStepTime(video.currentTime, video.duration, dir);
    if (!step) return;
    video.currentTime = step.time;
    S.cutEdit = L.cutSetHead(S.cutEdit, L.cutProductHeadFrame(S.cutEdit, S.cutDay.state[S.cutSelected], step.time));
    renderCutTimeline();
  }

  function cutJumpPoints() {
    return S.cutPv?.shots || [];
  }

  function cutSyncDragPlayback(kind) {
    const video = el("cutVideo");
    const playing = S.cutShuttle.rate !== 0 || !!(video && !video.paused);
    const st = L.cutDragPlaybackState(kind, S.cutEdit, { player: S.cutPlayer, playing });
    if (st.pause && playing) {
      cutStopShuttle({ confirmFrame: false });
    } else if (S.cutShuttle.rate > 0) {
      S.cutStopAtOut = st.stopAtOut;
    } else {
      S.cutStopAtOut = false;
    }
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
    cutStopShuttle({ confirmFrame: false });
    S.cutPlayer = "product";
    delete video.dataset.src;
    const nextSrc = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
    if (video.dataset.productSrc !== nextSrc) {
      video.dataset.productSrc = nextSrc;
      video.src = nextSrc;
    }
    if (S.cutEdit) {
      S.cutEdit = L.cutSetHead(S.cutEdit, L.cutProductHeadFrame(S.cutEdit, rec, video.currentTime || 0));
    }
    renderCutTimeline();
  }

  function cutUsePreview() {
    cutStopShuttle({ confirmFrame: false });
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
    delete video.dataset.productSrc;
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

  /** 更新走帶列右側格號提示（精簡文字＋完整 hover tooltip）。 */
  function renderCutFrameNote() {
    const note = el("cutFrameNote");
    if (!note) return;
    const ctx = { player: S.cutPlayer, pv: S.cutPv, shownFrame: S.cutShownFrame };
    note.textContent = L.cutFrameNote(ctx);
    note.title = L.cutFrameNoteTitle(ctx);
  }

  /** 播放中僅更新播放頭、時間碼與狀態字（若 zoom 捲動則退回完整 renderCutTimeline）。 */
  function renderCutPlayhead(prevZoom) {
    const edit = S.cutEdit;
    if (!edit || !el("cutTl")) return;
    const win = edit.zoom;
    if (prevZoom && (prevZoom.a !== win.a || prevZoom.b !== win.b)) {
      renderCutTimeline();
      return;
    }
    const pos = (f) => L.cutPos(f, win) * 100;
    const headEl = el("cutTlHead");
    if (headEl) {
      const headVisible = edit.head >= win.a && edit.head <= win.b;
      headEl.classList.toggle("hidden", !headVisible);
      if (headVisible) {
        const hL = pos(edit.head);
        const hR = Math.min(pos(edit.head + 1), 100);
        headEl.style.left = `${hL.toFixed(4)}%`;
        headEl.style.width = `${Math.max(hR - hL, 0).toFixed(4)}%`;
      }
    }
    const tc = el("cutTc");
    if (tc) tc.textContent = L.cutTimecode(L.cutTimeOf(edit, edit.head));
    renderCutFrameNote();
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
        const clampEnd = Number.isFinite(S.cutThumbs.clampedTo)
          ? Math.round((S.cutThumbs.clampedTo - edit.origin) / L.CUT_FRAME)
          : edit.view.b + 1;
        const tailEnd = Math.min(edit.view.b + 1, Math.max(clampEnd, items[items.length - 1].f + 1));
        strip.innerHTML = items
          .map((it, i) => {
            const next = i + 1 < items.length ? items[i + 1].f : tailEnd;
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
    const ioEl = el("cutIo");
    const ioSig = `${edit.inF}|${edit.outF}|${edit.origin}|${edited ? 1 : 0}`;
    if (ioEl.dataset.sig !== ioSig) {
      ioEl.dataset.sig = ioSig;
      ioEl.classList.toggle("cut-edited", edited);
      ioEl.innerHTML = `
      <button type="button" class="cut-io-jump" data-cut-jump="in" title="跳到起點（第 1 格）"><small>IN</small>${L.cutTimecode(inT)}</button>
      <button type="button" class="cut-io-jump" data-cut-jump="out" title="跳到終點（最後 1 格）"><small>OUT</small>${L.cutTimecode(L.cutTimeOf(edit, edit.outF))}</button>
      <span><small>DUR</small>${(frames * L.CUT_FRAME).toFixed(2)}s · ${frames}f</span>
      ${edited ? `<span class="cut-io-flag" title="起訖已修改，按下方「重新輸出影片」才生效">已改</span>` : ""}`;
    }
    el("cutMonitorSrc").textContent = S.cutPlayer === "preview" ? "ch04 預覽" : "成品";
    renderCutShuttleUi();

    const curRec = S.cutDay.state[S.cutSelected];
    const req = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now(), {
      watchRunning: App.cutWatchRunning?.(),
    });
    const recutState = L.cutRecutActionState({ edit, rec: curRec, req, shownFrame: S.cutShownFrame });
    const recut = el("cutRecutBtn");
    recut.disabled = recutState.disabled;
    recut.textContent = recutState.text;
    recut.classList.toggle("primary", recutState.primary);
    recut.title = recutState.title;
    const cancelBtn = el("cutCancelReqBtn");
    if (cancelBtn) {
      cancelBtn.classList.toggle("hidden", !recutState.showCancel);
      cancelBtn.disabled = !recutState.showCancel;
    }
    el("cutUndoBtn").disabled = !L.cutCanUndo(edit);
    const canWiden = L.cutCanWiden(edit);
    el("cutWidenBtn").disabled = !canWiden;
    el("cutWidenBtn").title = canWiden ? "時間軸前後各多 30 秒（起點錯很多時用）" : "已達預覽最大範圍上限（20 分鐘）";
    el("cutShowProductBtn").disabled = !curRec?.output;
    el("cutShowProductBtn").classList.toggle("active", S.cutPlayer === "product");
    el("cutShowPreviewBtn").classList.toggle("active", S.cutPlayer === "preview");
    const clampEl = el("cutClampNotice");
    if (clampEl) {
      const clampText = S.cutPlayer === "preview" ? L.cutPreviewClampNotice(S.cutPv) : "";
      clampEl.textContent = clampText;
      clampEl.classList.toggle("hidden", !clampText);
    }
    renderCutFrameNote();
  }

  function renderCutRequestNote() {
    const node = el("cutRequestNote");
    const st = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now(), {
      watchRunning: App.cutWatchRunning?.(),
    });
    if (node) {
      node.className = `cut-request-note cut-req-${st.kind}${st.kind === "none" ? " hidden" : ""}`;
      node.textContent = st.text;
    }
    const cancelBtn = el("cutCancelReqBtn");
    if (cancelBtn) {
      const showCancel = Boolean(st.waitingRecording || st.kind === "stale");
      cancelBtn.classList.toggle("hidden", !showCancel);
      cancelBtn.disabled = !showCancel;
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
    const curReq = L.cutRequestState(slug, S.cutDay.pending, S.cutDay.results, Date.now(), {
      watchRunning: App.cutWatchRunning?.(),
    });
    const act = L.cutRecutActionState({ edit: S.cutEdit, rec, req: curReq, shownFrame: S.cutShownFrame });
    if (act.disabled) return;
    const range = `${L.cutClockText(req.start)}–${L.cutClockText(req.end)}（${req.frames} 格）`;
    const actionLabel = act.isQueuedEditable ? "更新排隊剪點" : "送出重剪";
    try {
      await invoke("cut_request", { day, slug, start: req.start, frames: req.frames });
      S.cutSubmitted = { slug, start: req.start, frames: req.frames };
      await invoke("cut_save_review", { day, slug, verdict: "重剪" });
      logDecision(`[剪輯] ${actionLabel}：${slug}　${rec?.start_clock || "?"}–${rec?.end_clock || "?"} → ${range}`);
    } catch (err) {
      el("cutActionNote").textContent = `⚠ 送不出去：${err}`;
      logDecision(`[剪輯] ${actionLabel}失敗：${slug}　${range}　${err}`);
      return;
    }
    el("cutActionNote").textContent = "";
    await App.loadCutDay();
  }

  async function cutCancelRecut() {
    const slug = S.cutSelected;
    if (!slug) return;
    const day = L.cutDayKey(el("cutDate").value);
    try {
      await invoke("cut_request", { day, slug, cancel: true });
      if (S.cutSubmitted?.slug === slug) S.cutSubmitted = null;
      logDecision(`[剪輯] 取消排隊重剪：${slug}（${day}）`);
    } catch (err) {
      const note = el("cutActionNote");
      if (note) note.textContent = `⚠ 取消排隊失敗：${err}`;
      logDecision(`[剪輯] 取消排隊失敗：${slug}（${day}）　${err}`);
      return;
    }
    const note = el("cutActionNote");
    if (note) note.textContent = "";
    await App.loadCutDay();
  }

  function cutLeaveOk() {
    if (!S.cutEdit || !L.cutHasUnsubmittedEdit(S.cutEdit, S.cutSelected, S.cutSubmitted)) return true;
    return window.confirm(`「${S.cutSelected}」的起訖改了還沒按「重新輸出影片」，要放棄修改嗎？`);
  }

  function cutFollowPlayback(video) {
    const seq = ++cutFollowSeq;
    const update = (mediaTime, fromVideoFrame = true) => {
      if (seq !== cutFollowSeq || video.paused || !S.cutEdit || !(S.cutShuttle.rate > 0)) return false;
      if (S.cutDrag || video.seeking) return true;
      const prevZoom = S.cutEdit.zoom;
      if (S.cutPlayer === "preview") {
        if (!S.cutPv?.map) return false;
        const got = fromVideoFrame ? L.cutFrameOfMedia(S.cutPv.map, mediaTime) : L.cutFrameOfSeekTime(S.cutPv.map, mediaTime);
        if (L.cutHitOutStop(S.cutEdit, got, S.cutStopAtOut)) {
          cutStopShuttle({ confirmFrame: false });
          S.cutEdit = L.cutSetHead(S.cutEdit, S.cutEdit.outF);
          S.cutShownFrame = null;
          cutSeekHead();
          renderCutTimeline();
          return false;
        }
        S.cutEdit = L.cutSetHead(S.cutEdit, got);
        S.cutShownFrame = { want: S.cutEdit.head, got: S.cutEdit.head };
        renderCutPlayhead(prevZoom);
        return true;
      }
      if (S.cutPlayer === "product") {
        const curRec = S.cutDay.state[S.cutSelected];
        const got = L.cutProductHeadFrame(S.cutEdit, curRec, mediaTime);
        S.cutEdit = L.cutSetHead(S.cutEdit, got);
        renderCutPlayhead(prevZoom);
        return true;
      }
      return false;
    };

    if (typeof video.requestVideoFrameCallback === "function") {
      const step = (_now, meta) => {
        if (update(meta.mediaTime, true)) video.requestVideoFrameCallback(step);
      };
      video.requestVideoFrameCallback(step);
    } else {
      const step = () => {
        if (update(video.currentTime, false)) requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    }
  }

  function initCutTimeline() {
    const releaseSlowKeys = () => {
      cutKeyKDown = false;
      cutClearSlowHold();
      if (S.cutShuttle?.mode === "slow") cutStopShuttle({ confirmFrame: true });
    };
    window.addEventListener("blur", releaseSlowKeys);
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) releaseSlowKeys();
    });

    document.addEventListener("keydown", (e) => {
      if (S.viewMode !== "cut" || !S.cutEdit || e.ctrlKey || e.altKey || e.metaKey) return;
      if (App.modalShown()) return;
      const a = document.activeElement;
      if (a && (a.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(a.tagName))) return;
      const r = L.cutKey(S.cutEdit, e.key, e.shiftKey, cutJumpPoints(), e.code);
      if (r.action === null) return;
      e.preventDefault();
      if (r.action === "play") {
        if (e.repeat) return;
        cutClearSlowHold();
        cutShuttleCommand("toggle");
        return;
      }
      if (r.action === "shuttle_stop") {
        cutKeyKDown = true;
        cutClearSlowHold();
        if (!e.repeat) cutShuttleCommand("stop");
        return;
      }
      if (r.action === "shuttle_rev" || r.action === "shuttle_fwd") {
        if (e.repeat) return;
        const dir = r.action === "shuttle_rev" ? -1 : 1;
        if (cutKeyKDown) {
          cutClearSlowHold();
          cutStepSingleFrame(dir);
          cutSlowHoldDir = dir;
          cutSlowHoldTimer = setTimeout(() => {
            cutSlowHoldTimer = null;
            if (!cutKeyKDown || cutSlowHoldDir !== dir || S.viewMode !== "cut" || !S.cutEdit) return;
            cutShuttleCommand(dir < 0 ? "slow_rev" : "slow_fwd");
          }, L.CUT_SHUTTLE_HOLD_MS);
          return;
        }
        cutShuttleCommand(dir < 0 ? "rev" : "fwd");
        return;
      }
      const moved = r.edit.head !== S.cutEdit.head;
      S.cutEdit = r.edit;
      if (moved) {
        if (S.cutShuttle.rate < 0 || S.cutShuttle.rate > 1 || S.cutShuttle.mode === "slow") {
          cutStopShuttle({ confirmFrame: false });
        } else {
          cutSyncDragPlayback("head");
        }
        cutShowHead();
      } else {
        renderCutTimeline();
      }
    });

    document.addEventListener("keyup", (e) => {
      const k = L.cutNormalizeKey(e.key, e.code);
      if (k === "k") {
        cutKeyKDown = false;
        cutClearSlowHold();
        if (S.cutShuttle?.mode === "slow") cutStopShuttle({ confirmFrame: true });
      } else if (k === "j" && (cutSlowHoldDir === -1 || (S.cutShuttle?.mode === "slow" && S.cutShuttle.rate < 0))) {
        cutClearSlowHold();
        if (S.cutShuttle?.mode === "slow") cutStopShuttle({ confirmFrame: true });
      } else if (k === "l" && (cutSlowHoldDir === 1 || (S.cutShuttle?.mode === "slow" && S.cutShuttle.rate > 0))) {
        cutClearSlowHold();
        if (S.cutShuttle?.mode === "slow") cutStopShuttle({ confirmFrame: true });
      }
    });
  }

  Object.assign(App, {
    resetCutTimeline,
    syncCutEditForRecord,
    cutWireTimeline,
    cutStopShuttle,
    renderCutTimeline,
    renderCutRequestNote,
    cutCancelRecut,
    cutLeaveOk,
    initCutTimeline,
  });
})(window);
