/**
 * Frontend entrypoint: wires startup initialization, app updates, global shortcuts,
 * and boots all UI modules in explicit order.
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke } = App.tauri;
  const {
    el,
    showProgress,
    hideProgress,
    modalShown,
    applyAppConfig,
    refreshApiKeyStatus,
  } = App;

  async function startupActions(ui) {
    if (ui?.open_collab_on_start || ui?.auto_refresh_on_start) await App.openCollab();
    if (ui?.auto_refresh_on_start && !el("inewsAutoToggle").checked) {
      el("inewsAutoToggle").checked = true;
      App.toggleInewsAuto();
    }
  }

  async function showCurrentVersion() {
    try {
      const version = await window.__TAURI__.app.getVersion();
      el("versionLabel").textContent = `目前版本 v${version}`;
    } catch {
      el("versionLabel").textContent = "";
    }
  }

  async function checkForUpdate({ silent }) {
    const status = el("updateStatus");
    const setStatus = (t) => { if (status) status.textContent = t; };
    setStatus("檢查中…");

    let update;
    try {
      update = await window.__TAURI__.updater.check();
    } catch (err) {
      if (!silent) setStatus(`⚠ 檢查更新失敗：${err}`);
      return;
    }

    if (!update) {
      if (!silent) setStatus("已經是最新版本。");
      return;
    }

    const ok = window.confirm(
      `有新版本 v${update.version}（目前 v${update.currentVersion}）。\n\n` +
        (update.body ? `更新內容：\n${update.body}\n\n` : "") +
        "要現在下載並安裝嗎？安裝完成後工具會自動重新啟動。",
    );
    if (!ok) {
      setStatus(`有新版本 v${update.version}，可隨時回到這裡更新。`);
      return;
    }

    try {
      let downloaded = 0;
      let total = 0;
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
          showProgress(0, total || 1, "下載更新中…");
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength ?? 0;
          showProgress(
            downloaded,
            total || 1,
            total ? `下載更新 ${Math.round((downloaded / total) * 100)}%` : "下載更新中…",
          );
        } else if (event.event === "Finished") {
          showProgress(1, 1, "安裝中…");
        }
      });
      hideProgress();
      setStatus("更新完成，即將重新啟動…");
      await window.__TAURI__.process.relaunch();
    } catch (err) {
      hideProgress();
      setStatus(`⚠ 更新失敗：${err}`);
    }
  }

  async function initFromConfig() {
    let config = null;
    try {
      config = await invoke("get_config");
      applyAppConfig(config);
    } catch (err) {
      console.error("讀取設定失敗", err);
    }
    await App.loadEvening();
    if (!config) return;
    await startupActions(config.ui);
    if (config.cut?.enabled) await App.loadCutWatch();
    const folder = config.import.default_folder;
    if (folder) await App.importFolder(folder);
  }

  function initGlobalShortcuts() {
    document.addEventListener("keydown", (e) => {
      if (!e.ctrlKey || e.altKey || e.shiftKey) return;
      if (el("settingsBackdrop") || modalShown()) return;
      if (S.viewMode !== "script") return;

      if (e.key === "Enter") {
        if (el("writeBackBtn").disabled) return;
        e.preventDefault();
        App.writeBackToCollab();
      } else if (e.key === "r" || e.key === "R") {
        if (el("compareBtn").disabled) return;
        e.preventDefault();
        App.compareWithCollabDoc();
      }
    });
  }

  function boot() {
    App.initShared();
    App.initScriptList();
    App.initInewsAuto();
    App.initCollab();
    App.initModals();
    App.initEvening();
    App.initCutPage();
    App.initCutTimeline();
    initGlobalShortcuts();
    refreshApiKeyStatus();
    initFromConfig();
    checkForUpdate({ silent: true });
  }

  Object.assign(App, {
    showCurrentVersion,
    checkForUpdate,
  });

  boot();
})(window);
