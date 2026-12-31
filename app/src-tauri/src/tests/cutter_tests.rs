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
    let rt_models = Path::new(r"C:\rt\models");
    let env = cutter_env(&cfg, Some(rt_ff), Some(rt_models));
    assert_eq!(
        env,
        vec![
            ("NEWS_CUT_ROOT", r"D:\cut".to_string()),
            ("NEWS_CUT_FFMPEG", rt_ff.display().to_string()),
            ("NEWS_CUT_MODELS", rt_models.display().to_string()),
        ]
    );
    assert_eq!(cutter_env(&cfg, None, None), vec![("NEWS_CUT_ROOT", r"D:\cut".to_string())], "沒元件也沒填：用 config.json 的");
    cfg.ffmpeg = r"C:\ff\ffmpeg.exe".into();
    cfg.recording_root = r"\\host\ch04".into();
    cfg.deliver_root = r"\\nas\upload".into();
    cfg.tape_dir = " ".into();
    let env = cutter_env(&cfg, Some(rt_ff), Some(rt_models));
    assert!(env.contains(&("NEWS_CUT_FFMPEG", r"C:\ff\ffmpeg.exe".to_string())), "設定的 ffmpeg 優先");
    assert!(env.contains(&("NEWS_CUT_MODELS", rt_models.display().to_string())));
    assert!(env.contains(&("NEWS_CUT_RECORDINGS", r"\\host\ch04".to_string())));
    assert!(env.contains(&("NEWS_CUT_DELIVER", r"\\nas\upload".to_string())));
    assert!(!env.iter().any(|(k, _)| *k == "NEWS_CUT_TAPES"), "空白不帶");
}

#[test]
fn pth_lists_the_cutter_folder() {
    let s = pth_content("python314", Path::new(r"C:\App\cutter"));
    assert_eq!(s, "python314.zip\r\n.\r\nLib\\site-packages\r\nC:\\App\\cutter\r\n");
}

fn build_test_zip(work: &Path, zip_name: &str, files: &[&str]) -> PathBuf {
    let stage = work.join(format!("stage_{zip_name}"));
    for rel in files {
        let p = stage.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"dummy").unwrap();
    }
    let zip = work.join(zip_name);
    let mut cmd = hidden("tar.exe");
    cmd.arg("-a").arg("-c").arg("-f").arg(&zip).arg("-C").arg(&stage);
    for top in ["python", "ffmpeg", "models"] {
        if stage.join(top).exists() {
            cmd.arg(top);
        }
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "tar failed: {}", String::from_utf8_lossy(&out.stderr));
    zip
}

#[test]
fn extract_runtime_zip_rejects_missing_ffmpeg_or_vad_model() {
    let root = std::env::temp_dir().join(format!("nst_rt_missing_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let base = root.join("cutter-runtime");
    let rt = base.join("2");

    let no_vad = build_test_zip(&root, "no_vad.zip", &["python/python.exe", "ffmpeg/ffmpeg.exe"]);
    let err = extract_runtime_zip(&no_vad, &rt).unwrap_err();
    assert!(err.contains("silero_vad.onnx"), "{err}");
    assert!(!rt.exists());
    assert!(!rt.with_extension("extracting").exists());

    let no_ff = build_test_zip(&root, "no_ff.zip", &["python/python.exe", "models/silero_vad.onnx"]);
    let err = extract_runtime_zip(&no_ff, &rt).unwrap_err();
    assert!(err.contains("ffmpeg.exe"), "{err}");
    assert!(!rt.exists());
    assert!(!rt.with_extension("extracting").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn extract_runtime_zip_installs_replaces_existing_and_cleans_old_version() {
    let root = std::env::temp_dir().join(format!("nst_rt_ok_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let base = root.join("cutter-runtime");
    let old_v1 = base.join("1");
    std::fs::create_dir_all(old_v1.join("python")).unwrap();
    std::fs::write(old_v1.join("python").join("python.exe"), b"old").unwrap();

    let rt = base.join("2");
    std::fs::create_dir_all(rt.join("python")).unwrap();
    std::fs::write(rt.join("python").join("stale.txt"), b"stale").unwrap();

    let valid = build_test_zip(
        &root,
        "valid.zip",
        &["python/python.exe", "ffmpeg/ffmpeg.exe", "models/silero_vad.onnx"],
    );
    let warnings = extract_runtime_zip(&valid, &rt).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(runtime_complete(&rt));
    assert!(!rt.join("python").join("stale.txt").exists(), "既有不完整資料夾應被替換");
    assert!(!rt.with_extension("old").exists(), "備份資料夾應清乾淨");
    assert!(!rt.with_extension("extracting").exists());
    assert!(!old_v1.exists(), "安裝 v2 成功後應自動清理舊版 1/");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn has_old_version_in_detects_only_valid_sibling_versions() {
    let root = std::env::temp_dir().join(format!("nst_rt_old_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // 只有暫存夾、空目錄與當前版本時不算舊版
    std::fs::create_dir_all(root.join("2").join("python")).unwrap();
    std::fs::write(root.join("2").join("python").join("python.exe"), b"v2").unwrap();
    std::fs::create_dir_all(root.join("2.extracting").join("python")).unwrap();
    std::fs::write(root.join("2.extracting").join("python").join("python.exe"), b"tmp").unwrap();
    std::fs::create_dir_all(root.join("1")).unwrap();
    assert!(!has_old_version_in(&root, "2"));

    // 出現 1/python/python.exe 才回 true
    std::fs::create_dir_all(root.join("1").join("python")).unwrap();
    std::fs::write(root.join("1").join("python").join("python.exe"), b"v1").unwrap();
    assert!(has_old_version_in(&root, "2"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn verify_and_extract_rejects_mismatched_sha256_without_touching_existing_or_source_zip() {
    let root = std::env::temp_dir().join(format!("nst_rt_p119_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let base = root.join("cutter-runtime");
    let old_v1 = base.join("1");
    std::fs::create_dir_all(old_v1.join("python")).unwrap();
    std::fs::write(old_v1.join("python").join("python.exe"), b"old-v1").unwrap();

    let rt = base.join("2");
    std::fs::create_dir_all(rt.join("python")).unwrap();
    std::fs::write(rt.join("python").join("keep.txt"), b"existing").unwrap();

    let fake_zip = build_test_zip(
        &root,
        "cutter-runtime-2.zip",
        &["python/python.exe", "ffmpeg/ffmpeg.exe", "models/silero_vad.onnx"],
    );

    let err = verify_and_extract(&fake_zip, &rt).unwrap_err();
    assert!(err.contains("SHA-256"), "錯誤訊息應說明 SHA-256 不符：{err}");
    assert!(!runtime_complete(&rt), "雜湊不符絕不可完成安裝");
    assert_eq!(std::fs::read(rt.join("python").join("keep.txt")).unwrap(), b"existing", "既有目錄不可被覆蓋");
    assert_eq!(std::fs::read(old_v1.join("python").join("python.exe")).unwrap(), b"old-v1", "舊版目錄不可被動到");
    assert!(fake_zip.is_file(), "離線安裝不可刪除使用者挑選的壓縮檔");
    assert!(!rt.with_extension("extracting").exists(), "不可殘留解壓暫存資料夾");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn offline_install_command_verifies_sha256_and_preserves_user_file() {
    let src = include_str!("../cutter.rs").replace("\r\n", "\n");
    let start = src.find("pub async fn cut_runtime_install_from_file(").expect("找不到 cut_runtime_install_from_file");
    let end = src[start..].find("\n}\n").map(|i| start + i).expect("找不到函式結尾");
    let body: String = src[start..end]
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(body.contains("verify_and_extract("), "離線安裝必須呼叫 verify_and_extract 核對 SHA-256");
    assert!(!body.contains("extract_runtime_zip("), "離線安裝不可略過驗證直接呼叫 extract_runtime_zip");
    assert!(!body.contains("remove_file("), "離線安裝不可刪除使用者挑的壓縮檔");
}

#[test]
fn python_has_rapidocr_returns_false_for_empty_or_missing_exe() {
    assert!(!python_has_rapidocr(""));
    assert!(!python_has_rapidocr("   "));
    assert!(!python_has_rapidocr(r"C:\nonexistent-nst-python-99999\python.exe"));
}
