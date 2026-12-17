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
    cfg.deliver_root = r"\\nas\upload".into();
    cfg.tape_dir = " ".into();
    let env = cutter_env(&cfg, Some(rt_ff));
    assert!(env.contains(&("NEWS_CUT_FFMPEG", r"C:\ff\ffmpeg.exe".to_string())), "設定的 ffmpeg 優先");
    assert!(env.contains(&("NEWS_CUT_RECORDINGS", r"\\host\ch04".to_string())));
    assert!(env.contains(&("NEWS_CUT_DELIVER", r"\\nas\upload".to_string())));
    assert!(!env.iter().any(|(k, _)| *k == "NEWS_CUT_TAPES"), "空白不帶");
}

#[test]
fn pth_lists_the_cutter_folder() {
    let s = pth_content("python314", Path::new(r"C:\App\cutter"));
    assert_eq!(s, "python314.zip\r\n.\r\nLib\\site-packages\r\nC:\\App\\cutter\r\n");
}
