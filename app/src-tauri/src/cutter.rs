//! 剪輯程式（news_cut）呼叫與元件管理：程式隨 App 打包，精簡版 Python＋ffmpeg 元件依需求下載至 App 資料夾，設定值透過 `NEWS_CUT_*` 環境變數傳入。

use news_script_core::config::CutConfig;
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

/// 剪輯元件的版本。換 Python／Pillow／ffmpeg／OCR／VAD 時加一，並重跑 `.github/workflows/cutter-runtime.yml`。
pub const RUNTIME_VERSION: &str = "2";
const RUNTIME_URL: &str =
    "https://github.com/JohnnyShihHg/news-script-tool/releases/download/cutter-runtime-2/cutter-runtime-2.zip";
/// 下載的壓縮檔一定要是這個 SHA-256（小寫 hex）。空字串＝這一版還沒有元件可下載。
/// `cutter-runtime-2` GitHub Release 正式產物（178,358,846 bytes，170.10 MB）。
const RUNTIME_SHA256: &str = "6d29b35c21356e0db688b43099cd1533173d85a75386f0cbc1c8b3f829c1ecda";
/// 剪輯元件壓縮檔預估大小（MB），供前端顯示統一引用。
pub const RUNTIME_SIZE_MB: u64 = 170;

/// 剪輯程式這次要怎麼叫。
pub struct Cutter {
    pub python: PathBuf,
    pub dir: PathBuf,
    pub env: Vec<(&'static str, String)>,
}

pub const RUNTIME_MISSING: &str = "這台還沒有剪輯元件 v2：請到「設定 → 剪輯 → 程式」或剪輯頁下載安裝";

fn runtime_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|d| plain_path(d.join("cutter-runtime").join(RUNTIME_VERSION)))
        .map_err(|e| format!("找不到 App 的資料夾：{e}"))
}

fn runtime_python(dir: &Path) -> PathBuf {
    dir.join("python").join("python.exe")
}

fn runtime_ffmpeg(dir: &Path) -> PathBuf {
    dir.join("ffmpeg").join("ffmpeg.exe")
}

fn runtime_models(dir: &Path) -> PathBuf {
    dir.join("models")
}

fn runtime_vad_model(dir: &Path) -> PathBuf {
    runtime_models(dir).join("silero_vad.onnx")
}

fn runtime_complete(dir: &Path) -> bool {
    runtime_python(dir).is_file() && runtime_ffmpeg(dir).is_file() && runtime_vad_model(dir).is_file()
}

fn is_staging_dir_name(name: &str) -> bool {
    name.ends_with(".extracting") || name.ends_with(".part") || name.ends_with(".old")
}

pub(super) fn has_old_version_in(base: &Path, current_version: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(base) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == current_version || is_staging_dir_name(name) {
            continue;
        }
        if runtime_python(&path).is_file() {
            return true;
        }
    }
    false
}

pub(super) fn cleanup_old_runtimes(base: &Path, current_version: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let entries = match std::fs::read_dir(base) {
        Ok(e) => e,
        Err(err) => {
            warnings.push(format!("讀取剪輯元件目錄 {} 失敗：{err}", base.display()));
            return warnings;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == current_version || is_staging_dir_name(name) {
            continue;
        }
        if let Err(err) = std::fs::remove_dir_all(&path) {
            warnings.push(format!("清理舊版剪輯元件 {} 失敗：{err}", path.display()));
        }
    }
    warnings
}

/// 空白或舊版預設 `python`（Store 空殼）改用下載的剪輯元件。
fn wants_runtime_python(setting: &str) -> bool {
    matches!(setting.trim(), "" | "python" | "python.exe")
}

/// 要叫哪個 Python。`runtime`＝已下載的剪輯元件裡的 python.exe（沒有就 None）。
fn pick_python(setting: &str, runtime: Option<&Path>) -> Result<PathBuf, String> {
    if !wants_runtime_python(setting) {
        return Ok(PathBuf::from(setting.trim()));
    }
    runtime
        .map(Path::to_path_buf)
        .ok_or_else(|| RUNTIME_MISSING.to_string())
}

/// 帶給剪輯程式的環境變數：設定有填的才帶；ffmpeg 沒填但有剪輯元件就用元件裡的；有 models 資料夾就帶 `NEWS_CUT_MODELS`。
fn cutter_env(
    cfg: &CutConfig,
    runtime_ffmpeg: Option<&Path>,
    runtime_models: Option<&Path>,
) -> Vec<(&'static str, String)> {
    let mut env = vec![("NEWS_CUT_ROOT", cfg.root.trim().to_string())];
    let ffmpeg = match cfg.ffmpeg.trim() {
        "" => runtime_ffmpeg.map(|p| p.display().to_string()).unwrap_or_default(),
        set => set.to_string(),
    };
    let models = runtime_models.map(|p| p.display().to_string()).unwrap_or_default();
    for (key, value) in [
        ("NEWS_CUT_FFMPEG", ffmpeg),
        ("NEWS_CUT_MODELS", models),
        ("NEWS_CUT_RECORDINGS", cfg.recording_root.trim().to_string()),
        ("NEWS_CUT_TAPES", cfg.tape_dir.trim().to_string()),
        ("NEWS_CUT_RUNDOWN_URL", cfg.rundown_url.trim().to_string()),
        ("NEWS_CUT_BAR", cfg.bar_png.trim().to_string()),
        ("NEWS_CUT_DELIVER", cfg.deliver_root.trim().to_string()),
    ] {
        if !value.is_empty() {
            env.push((key, value));
        }
    }
    env
}

/// 嵌入版 Python 只看 `pythonXY._pth` 列的路徑（不看 PYTHONPATH），每次檢查補入剪輯程式資料夾。
fn write_pth(python_dir: &Path, cutter_dir: &Path) -> Result<(), String> {
    let pth = std::fs::read_dir(python_dir)
        .map_err(|e| format!("讀不到 {}：{e}", python_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "_pth"))
        .ok_or_else(|| format!("剪輯元件不完整：{} 沒有 ._pth", python_dir.display()))?;
    let stem = pth.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let want = pth_content(&stem, cutter_dir);
    if std::fs::read_to_string(&pth).ok().as_deref() != Some(want.as_str()) {
        std::fs::write(&pth, want).map_err(|e| format!("寫不進 {}：{e}", pth.display()))?;
    }
    Ok(())
}

fn pth_content(stem: &str, cutter_dir: &Path) -> String {
    format!("{stem}.zip\r\n.\r\nLib\\site-packages\r\n{}\r\n", cutter_dir.display())
}

/// 拿掉 `\\?\` 前綴（Tauri `resource_dir` 會帶此字樣，cmd.exe 會誤判為不支援的 UNC 路徑）。
pub(crate) fn plain_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// 這次要怎麼叫剪輯程式。
pub fn resolve(app: &tauri::AppHandle, cfg: &CutConfig) -> Result<Cutter, String> {
    let dir = plain_path(match cfg.program_dir.trim() {
        "" => app
            .path()
            .resource_dir()
            .map(|d| d.join("cutter"))
            .map_err(|e| format!("找不到 App 內建的剪輯程式：{e}"))?,
        set => PathBuf::from(set),
    });
    if !dir.join("news_cut").join("__main__.py").is_file() {
        return Err(format!("找不到剪輯程式：{}（設定 → 剪輯 → 剪輯程式資料夾）", dir.display()));
    }
    let rt = runtime_dir(app)?;
    let installed = runtime_complete(&rt);
    let python = pick_python(&cfg.python, installed.then(|| runtime_python(&rt)).as_deref())?;
    if installed && python == runtime_python(&rt) {
        write_pth(&rt.join("python"), &dir)?;
    }
    let ffmpeg = runtime_ffmpeg(&rt);
    let models = runtime_models(&rt);
    let mut env = cutter_env(
        cfg,
        ffmpeg.is_file().then_some(ffmpeg.as_path()),
        models.is_dir().then_some(models.as_path()),
    );
    env.push((
        "NEWS_CUT_APP_VERSION",
        app.package_info().version.to_string(),
    ));
    Ok(Cutter { python, dir, env })
}

impl Cutter {
    /// `python -X utf8 -m news_cut <args>`，不開黑窗。
    pub fn command(&self, args: &[String]) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.python);
        cmd.args(["-X", "utf8", "-m", "news_cut"])
            .args(args)
            .current_dir(&self.dir)
            .envs(self.env.iter().map(|(k, v)| (*k, v.as_str())));
        no_window(&mut cmd);
        cmd
    }
}

/// 檢查自訂 Python 是否裝有 `rapidocr_onnxruntime`。找不到執行檔或沒有套件一律回 `false`。
pub(super) fn python_has_rapidocr(python: &str) -> bool {
    let exe = python.trim();
    if exe.is_empty() {
        return false;
    }
    hidden(exe)
        .args([
            "-X",
            "utf8",
            "-c",
            "import importlib.util, sys; sys.exit(0 if importlib.util.find_spec('rapidocr_onnxruntime') else 1)",
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 剪輯頁用：剪輯元件裝了沒、需不需要、自訂 Python 是否缺少 RapidOCR。
#[tauri::command]
pub async fn cut_runtime_status(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, super::AppState>,
) -> Result<serde_json::Value, String> {
    super::require_main_window(&window)?;
    let cfg = super::lock_or_recover(&state.config).cut.clone();
    let rt = runtime_dir(&app)?;
    let installed = runtime_complete(&rt);
    let needed = wants_runtime_python(&cfg.python);
    let has_old = rt
        .parent()
        .is_some_and(|base| has_old_version_in(base, RUNTIME_VERSION));
    let custom_python_missing_rapidocr = if needed {
        false
    } else {
        let py = cfg.python.clone();
        tauri::async_runtime::spawn_blocking(move || !python_has_rapidocr(&py))
            .await
            .unwrap_or(false)
    };
    Ok(serde_json::json!({
        "installed": installed,
        // 設定指定了自己的 Python（例：這台的桌面版）就不需要元件
        "needed": needed,
        "custom_python_missing_rapidocr": custom_python_missing_rapidocr,
        "available": !RUNTIME_SHA256.is_empty(),
        "version": RUNTIME_VERSION,
        "zip_name": format!("cutter-runtime-{RUNTIME_VERSION}.zip"),
        "size_mb": RUNTIME_SIZE_MB,
        "has_old_version": has_old,
        "dir": rt.display().to_string(),
    }))
}

static RUNTIME_INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct ResetInstallFlag;
impl Drop for ResetInstallFlag {
    fn drop(&mut self) {
        RUNTIME_INSTALLING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// 下載剪輯元件：下載 → 檢查 SHA-256 → 解壓到暫存資料夾 → 改名成正式資料夾。
/// 進度用 `cut-runtime-progress` 事件 `{done, total}`（位元組）送給主視窗。
#[tauri::command]
pub async fn cut_runtime_install(window: tauri::Window, app: tauri::AppHandle) -> Result<(), String> {
    super::require_main_window(&window)?;
    if RUNTIME_SHA256.is_empty() {
        return Err("這一版還沒有剪輯元件可以下載".into());
    }
    let rt = runtime_dir(&app)?;
    if runtime_complete(&rt) {
        return Ok(());
    }
    if RUNTIME_INSTALLING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return Err("剪輯元件正在下載安裝中，請稍候完成".into());
    }
    let _guard = ResetInstallFlag;
    let base = rt.parent().ok_or("剪輯元件資料夾不對")?.to_path_buf();
    std::fs::create_dir_all(&base).map_err(|e| format!("建立 {} 失敗：{e}", base.display()))?;
    let zip = base.join(format!("cutter-runtime-{RUNTIME_VERSION}.zip.part"));
    if let Err(err) = download(&window, RUNTIME_URL, &zip).await {
        if zip.exists() {
            if let Err(e) = std::fs::remove_file(&zip) {
                eprintln!("[剪輯] 下載暫存檔刪不掉：{}：{e}", zip.display());
            }
        }
        return Err(err);
    }
    let (zip2, rt2) = (zip.clone(), rt.clone());
    let result = tauri::async_runtime::spawn_blocking(move || verify_and_extract(&zip2, &rt2))
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::remove_file(&zip) {
        eprintln!("[剪輯] 下載暫存檔刪不掉：{}：{e}", zip.display());
    }
    let warnings = result?;
    for w in warnings {
        crate::storage::log_decision(&format!("[剪輯] {w}"));
    }
    Ok(())
}

/// 離線安裝剪輯元件：讓使用者從本機挑選預先保存的 `cutter-runtime-*.zip`，
/// 核對 `RUNTIME_SHA256` 後再解壓安裝（不刪除使用者挑選的檔案），供無法連線 GitHub 的新環境交接使用。
#[tauri::command]
pub async fn cut_runtime_install_from_file(
    window: tauri::Window,
    app: tauri::AppHandle,
) -> Result<Option<String>, String> {
    super::require_main_window(&window)?;
    let rt = runtime_dir(&app)?;
    if runtime_complete(&rt) {
        return Ok(Some(format!("剪輯元件已經安裝在 {}，不需重複安裝。", rt.display())));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .add_filter("剪輯元件壓縮檔", &["zip"])
        .pick_file(move |path| {
            let _ = tx.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    let Some(p) = picked else {
        return Ok(None);
    };
    let zip = p.into_path().map_err(|e| e.to_string())?;
    if RUNTIME_INSTALLING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return Err("剪輯元件正在安裝中，請稍候完成".into());
    }
    let _guard = ResetInstallFlag;
    let base = rt.parent().ok_or("剪輯元件資料夾不對")?.to_path_buf();
    std::fs::create_dir_all(&base).map_err(|e| format!("建立 {} 失敗：{e}", base.display()))?;
    let zip2 = zip.clone();
    let rt2 = rt.clone();
    let warnings = tauri::async_runtime::spawn_blocking(move || verify_and_extract(&zip2, &rt2))
        .await
        .map_err(|e| e.to_string())??;
    for w in warnings {
        crate::storage::log_decision(&format!("[剪輯] {w}"));
    }
    crate::storage::log_decision(&format!(
        "[剪輯] 已從本機壓縮檔安裝剪輯元件 v{RUNTIME_VERSION}：{} → {}",
        zip.display(),
        rt.display()
    ));
    Ok(Some(format!("已安裝至 {}", rt.display())))
}

async fn download(window: &tauri::Window, url: &str, to: &Path) -> Result<(), String> {
    use std::io::Write;
    let mut res = reqwest::Client::new()
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("下載剪輯元件失敗：{e}"))?;
    let total = res.content_length().unwrap_or(0);
    let mut file = std::fs::File::create(to).map_err(|e| format!("建立 {} 失敗：{e}", to.display()))?;
    let (mut done, mut last) = (0u64, 0u64);
    while let Some(chunk) = res.chunk().await.map_err(|e| format!("下載剪輯元件中斷：{e}"))? {
        file.write_all(&chunk).map_err(|e| format!("寫入 {} 失敗：{e}", to.display()))?;
        done += chunk.len() as u64;
        if done - last >= 1 << 20 || done == total {
            last = done;
            if let Err(e) = window.emit("cut-runtime-progress", serde_json::json!({"done": done, "total": total})) {
                eprintln!("[剪輯] 下載進度送不出去：{e}");
            }
        }
    }
    file.flush().map_err(|e| format!("寫入 {} 失敗：{e}", to.display()))
}

fn verify_and_extract(zip: &Path, rt: &Path) -> Result<Vec<String>, String> {
    let got = sha256_of(zip)?;
    if !got.eq_ignore_ascii_case(RUNTIME_SHA256) {
        return Err(format!("剪輯元件檔案不對（SHA-256 {got}），沒有安裝。請重試；一直這樣請回報"));
    }
    extract_runtime_zip(zip, rt)
}

pub(super) fn extract_runtime_zip(zip: &Path, rt: &Path) -> Result<Vec<String>, String> {
    let tmp = rt.with_extension("extracting");
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).map_err(|e| format!("清不掉 {}：{e}", tmp.display()))?;
    }
    std::fs::create_dir_all(&tmp).map_err(|e| format!("建立 {} 失敗：{e}", tmp.display()))?;
    // Windows 10 起內建的 tar 解得開 zip，比 Expand-Archive 快很多
    let out = hidden("tar.exe")
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(&tmp)
        .output()
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp);
            format!("解壓剪輯元件失敗：{e}")
        })?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!("解壓剪輯元件失敗：{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if !runtime_python(&tmp).is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("剪輯元件不完整：裡面沒有 python\\python.exe".into());
    }
    if !runtime_ffmpeg(&tmp).is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("剪輯元件不完整：裡面沒有 ffmpeg\\ffmpeg.exe".into());
    }
    if !runtime_vad_model(&tmp).is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("剪輯元件不完整：裡面沒有 models\\silero_vad.onnx".into());
    }
    let mut warnings = Vec::new();
    let backup = rt.with_extension("old");
    let had_rt = rt.exists();
    if had_rt {
        if backup.exists() {
            std::fs::remove_dir_all(&backup).map_err(|e| {
                let _ = std::fs::remove_dir_all(&tmp);
                format!("清不掉舊備份 {}：{e}", backup.display())
            })?;
        }
        std::fs::rename(rt, &backup).map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp);
            format!("備份既有剪輯元件失敗：{e}")
        })?;
    }
    if let Err(e) = std::fs::rename(&tmp, rt) {
        if had_rt && backup.exists() {
            if let Err(re) = std::fs::rename(&backup, rt) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(format!("安裝剪輯元件失敗：{e}（還原舊版也失敗：{re}）"));
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!("安裝剪輯元件失敗：{e}"));
    }
    if had_rt && backup.exists() {
        if let Err(e) = std::fs::remove_dir_all(&backup) {
            warnings.push(format!("清理舊元件備份 {} 失敗：{e}", backup.display()));
        }
    }
    if let Some(base) = rt.parent() {
        let current = rt
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(RUNTIME_VERSION);
        warnings.extend(cleanup_old_runtimes(base, current));
    }
    Ok(warnings)
}

/// 用 Get-FileHash 算 SHA-256；路徑透過 `$env:NST_HASH_PATH` 帶入以避開 PowerShell `-Command` 參數注入與空白解析錯誤。
fn sha256_of(path: &Path) -> Result<String, String> {
    let out = hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "(Get-FileHash -Algorithm SHA256 -LiteralPath $env:NST_HASH_PATH).Hash"])
        .env("NST_HASH_PATH", path)
        .output()
        .map_err(|e| format!("檢查剪輯元件失敗：{e}"))?;
    let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if hash.len() != 64 {
        return Err(format!("檢查剪輯元件失敗：{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(hash)
}

fn hidden(program: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    no_window(&mut cmd);
    cmd
}

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) fn no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
#[path = "tests/cutter_tests.rs"]
mod tests;
