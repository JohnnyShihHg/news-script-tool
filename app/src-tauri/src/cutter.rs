//! 剪輯程式（news_cut）怎麼跑（0.4.3，12/09 使用者決定）：
//! - 剪輯程式本身（`cutter\news_cut`，約 0.6 MB）跟著 App 安裝、一起更新。
//! - 剪輯元件（精簡版 Python＋Pillow＋ffmpeg，約 80 MB）不放進安裝檔：大部分電腦不剪片。
//!   要用的那台在剪輯頁按一次「下載剪輯元件」，從本專案 GitHub Release 下載到 App 自己的資料夾
//!   （`%LOCALAPPDATA%\tw.ebc.news-script-tool\cutter-runtime\<版本>`），檢查 SHA-256 後解壓。
//!   不裝系統版 Python、不動 PATH。
//! - 位址（ch04、2B、rundown、BAR）不寫在程式碼裡（程式碼公開）：設定填了就用環境變數 `NEWS_CUT_*`
//!   帶給剪輯程式，沒填它用自動剪輯資料夾 config.json 的值。
//!
//! 設定的「剪輯程式資料夾」「Python」填了就照填的用（這台 12/09 以前的桌面版 news-cut）。

use news_script_core::config::CutConfig;
use std::path::{Path, PathBuf};
use tauri::{Emitter, Manager};

/// 剪輯元件的版本。換 Python／Pillow／ffmpeg 時加一，並重跑 `.github/workflows/cutter-runtime.yml`。
pub const RUNTIME_VERSION: &str = "1";
const RUNTIME_URL: &str =
    "https://github.com/JohnnyShihHg/news-script-tool/releases/download/cutter-runtime-1/cutter-runtime-1.zip";
/// 下載的壓縮檔一定要是這個 SHA-256（小寫 hex）。空字串＝這一版還沒有元件可下載。
const RUNTIME_SHA256: &str = "b7155335c34d394f78aeaf4a8c63ed67731153651b6807e795a613351399729a";

/// 剪輯程式這次要怎麼叫。
pub struct Cutter {
    pub python: PathBuf,
    pub dir: PathBuf,
    pub env: Vec<(&'static str, String)>,
}

pub const RUNTIME_MISSING: &str = "這台還沒有剪輯元件：請到剪輯頁按「下載剪輯元件」（約 80 MB，只要一次）";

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

/// 設定的 Python 是不是「用剪輯元件」：空白，或舊版預設的 python（12/09 這台 `python` 是 Store 空殼）。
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

/// 帶給剪輯程式的環境變數：設定有填的才帶；ffmpeg 沒填但有剪輯元件就用元件裡的。
fn cutter_env(cfg: &CutConfig, runtime_ffmpeg: Option<&Path>) -> Vec<(&'static str, String)> {
    let mut env = vec![("NEWS_CUT_ROOT", cfg.root.trim().to_string())];
    let ffmpeg = match cfg.ffmpeg.trim() {
        "" => runtime_ffmpeg.map(|p| p.display().to_string()).unwrap_or_default(),
        set => set.to_string(),
    };
    for (key, value) in [
        ("NEWS_CUT_FFMPEG", ffmpeg),
        ("NEWS_CUT_RECORDINGS", cfg.recording_root.trim().to_string()),
        ("NEWS_CUT_TAPES", cfg.tape_dir.trim().to_string()),
        ("NEWS_CUT_RUNDOWN_URL", cfg.rundown_url.trim().to_string()),
        ("NEWS_CUT_BAR", cfg.bar_png.trim().to_string()),
    ] {
        if !value.is_empty() {
            env.push((key, value));
        }
    }
    env
}

/// 嵌入版 Python 只看 `pythonXY._pth` 列的路徑（不看 PYTHONPATH、不看目前資料夾），
/// 所以每次都把剪輯程式的資料夾寫進去。內容一樣就不動。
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

/// 拿掉 `\\?\` 前綴（`\\?\C:\a` → `C:\a`）。Tauri 的 resource_dir 會帶這個前綴，cmd.exe 把它當 UNC 路徑：
/// 「不支援 UNC 路徑…系統找不到指定的路徑」，run_watch.cmd 一跑就結束（0.4.4 剪輯頁啟動後馬上停）。
/// `\\?\UNC\server\share` 是網路路徑，換回 `\\server\share`。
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
    let installed = runtime_python(&rt).is_file();
    let python = pick_python(&cfg.python, installed.then(|| runtime_python(&rt)).as_deref())?;
    if installed && python == runtime_python(&rt) {
        write_pth(&rt.join("python"), &dir)?;
    }
    let ffmpeg = runtime_ffmpeg(&rt);
    let env = cutter_env(cfg, ffmpeg.is_file().then_some(ffmpeg.as_path()));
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

/// 剪輯頁用：剪輯元件裝了沒、需不需要。
#[tauri::command]
pub fn cut_runtime_status(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, super::AppState>,
) -> Result<serde_json::Value, String> {
    super::require_main_window(&window)?;
    let cfg = super::lock_or_recover(&state.config).cut.clone();
    let rt = runtime_dir(&app)?;
    Ok(serde_json::json!({
        "installed": runtime_python(&rt).is_file(),
        // 設定指定了自己的 Python（例：這台的桌面版）就不需要元件
        "needed": wants_runtime_python(&cfg.python),
        "available": !RUNTIME_SHA256.is_empty(),
        "version": RUNTIME_VERSION,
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
    if runtime_python(&rt).is_file() {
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
    download(&window, RUNTIME_URL, &zip).await?;
    let (zip2, rt2) = (zip.clone(), rt.clone());
    let result = tauri::async_runtime::spawn_blocking(move || verify_and_extract(&zip2, &rt2))
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::remove_file(&zip) {
        eprintln!("[剪輯] 下載暫存檔刪不掉：{}：{e}", zip.display());
    }
    result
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

fn verify_and_extract(zip: &Path, rt: &Path) -> Result<(), String> {
    let got = sha256_of(zip)?;
    if !got.eq_ignore_ascii_case(RUNTIME_SHA256) {
        return Err(format!("剪輯元件檔案不對（SHA-256 {got}），沒有安裝。請重試；一直這樣請回報"));
    }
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
        .map_err(|e| format!("解壓剪輯元件失敗：{e}"))?;
    if !out.status.success() {
        return Err(format!("解壓剪輯元件失敗：{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if !runtime_python(&tmp).is_file() {
        return Err("剪輯元件不完整：裡面沒有 python\\python.exe".into());
    }
    std::fs::rename(&tmp, rt).map_err(|e| format!("安裝剪輯元件失敗：{e}"))
}

/// 用 Windows 內建的 Get-FileHash 算 SHA-256（不為了這個加套件）。
/// 路徑用環境變數帶：-Command 後面多給的參數不會變成 $args，會被接在指令後面當程式碼解析
/// （0.4.5 別台下載剪輯元件時「運算式或陳述式中有未預期的 '…zip.part' 語彙基元」）。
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

fn no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_setting_blank_or_old_default_uses_the_runtime() {
        let rt = Path::new(r"C:\rt\python\python.exe");
        for s in ["", " ", "python", "python.exe"] {
            assert_eq!(pick_python(s, Some(rt)).unwrap(), rt, "{s:?}");
            assert_eq!(pick_python(s, None).unwrap_err(), RUNTIME_MISSING, "沒下載元件要說清楚");
        }
        // 自己指定的（這台的完整路徑、py）照用，不需要元件
        assert_eq!(pick_python(r"C:\Py\python.exe", None).unwrap(), Path::new(r"C:\Py\python.exe"));
        assert_eq!(pick_python("py", None).unwrap(), Path::new("py"));
    }

    #[test]
    fn sha256_of_reads_the_file_even_with_spaces_and_dots_in_the_path() {
        // 0.4.5：路徑被當成 PowerShell 程式碼解析，別台下載剪輯元件一律失敗
        let dir = std::env::temp_dir().join(format!("nst cutter hash {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cutter-runtime-1.zip.part");
        std::fs::write(&file, b"abc").unwrap();
        let hash = sha256_of(&file);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(hash.unwrap(), "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
    }

    #[test]
    fn plain_path_drops_the_verbatim_prefix_cmd_cannot_use() {
        // 0.4.4：resource_dir 帶 \\?\，cmd.exe 跑 run_watch.cmd 失敗、剪輯頁啟動後馬上停
        let p = |s: &str| plain_path(PathBuf::from(s));
        assert_eq!(p(r"\\?\C:\App\cutter"), PathBuf::from(r"C:\App\cutter"));
        assert_eq!(p(r"\\?\UNC\srv\share\cutter"), PathBuf::from(r"\\srv\share\cutter"));
        assert_eq!(p(r"C:\App\cutter"), PathBuf::from(r"C:\App\cutter"));
        assert_eq!(p(r"\\srv\share"), PathBuf::from(r"\\srv\share"));
    }

    #[test]
    fn env_carries_only_what_the_settings_fill_and_runtime_ffmpeg() {
        let mut cfg = CutConfig { root: r"D:\cut".into(), ..Default::default() };
        let rt_ff = Path::new(r"C:\rt\ffmpeg\ffmpeg.exe");
        let env = cutter_env(&cfg, Some(rt_ff));
        assert_eq!(env, vec![("NEWS_CUT_ROOT", r"D:\cut".to_string()), ("NEWS_CUT_FFMPEG", rt_ff.display().to_string())]);
        assert_eq!(cutter_env(&cfg, None), vec![("NEWS_CUT_ROOT", r"D:\cut".to_string())], "沒元件也沒填：用 config.json 的");
        cfg.ffmpeg = r"C:\ff\ffmpeg.exe".into();
        cfg.recording_root = r"\\host\ch04".into();
        cfg.tape_dir = " ".into();
        let env = cutter_env(&cfg, Some(rt_ff));
        assert!(env.contains(&("NEWS_CUT_FFMPEG", r"C:\ff\ffmpeg.exe".to_string())), "設定的 ffmpeg 優先");
        assert!(env.contains(&("NEWS_CUT_RECORDINGS", r"\\host\ch04".to_string())));
        assert!(!env.iter().any(|(k, _)| *k == "NEWS_CUT_TAPES"), "空白不帶");
    }

    #[test]
    fn pth_lists_the_cutter_folder() {
        let s = pth_content("python314", Path::new(r"C:\App\cutter"));
        assert_eq!(s, "python314.zip\r\n.\r\nLib\\site-packages\r\nC:\\App\\cutter\r\n");
    }
}
