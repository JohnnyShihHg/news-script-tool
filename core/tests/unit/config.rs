use super::*;

#[test]
fn default_config_round_trips_through_toml() {
    let cfg = Config::default();
    let s = toml::to_string_pretty(&cfg).unwrap();
    let back: Config = load_from_str(&s).unwrap();
    assert_eq!(back.filter.allowed_styles, cfg.filter.allowed_styles);
    assert_eq!(back.gemini.model, cfg.gemini.model);
    assert_eq!(back.punctuation.map.get(","), Some(&"，".to_string()));
    assert_eq!(back.inews.collab_room, "");
}

#[test]
fn collab_room_defaults_empty_and_round_trips() {
    let legacy = load_from_str("[inews]\npoll_seconds = 10\n").unwrap();
    assert_eq!(legacy.inews.collab_room, "");
    let mut cfg = Config::default();
    cfg.inews.collab_room = "helper4-20261217".into();
    let back: Config = load_from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
    assert_eq!(back.inews.collab_room, "helper4-20261217");
}

#[test]
fn cut_section_defaults_hidden_and_keeps_saved_root() {
    // 舊設定檔沒有 [cut]：分頁預設不顯示，路徑有預設值。
    let cfg = load_from_str("[ui]\ntheme = \"warm\"\n").unwrap();
    assert!(!cfg.cut.enabled);
    assert_eq!(cfg.cut.root, r"E:\自動剪輯");
    // 程式、Python、ffmpeg、位址預設空白＝用內建剪輯程式、下載的剪輯元件、config.json 的值
    assert!(cfg.cut.python.is_empty() && cfg.cut.program_dir.is_empty() && cfg.cut.ffmpeg.is_empty());
    assert!(cfg.cut.recording_root.is_empty() && cfg.cut.tape_dir.is_empty());
    assert!(cfg.cut.preview_dir.is_empty());
    // 舊版存下來的值照用（這台 12/09 填了完整路徑的 Python、桌面的剪輯程式）
    let old = load_from_str("[cut]\nprogram_dir = 'C:\\x\\news-cut'\npython = 'C:\\py\\python.exe'\n").unwrap();
    assert_eq!(old.cut.program_dir, r"C:\x\news-cut");
    assert_eq!(old.cut.python, r"C:\py\python.exe");
    let mut cfg = Config::default();
    cfg.cut.enabled = true;
    cfg.cut.root = r"D:\cut".into();
    let back: Config = load_from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
    assert!(back.cut.enabled);
    assert_eq!(back.cut.root, r"D:\cut");
}
