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

#[test]
fn deliver_root_and_collab_url_default_empty_and_round_trip() {
    let legacy = load_from_str("[inews]\npoll_seconds = 10\n[cut]\nenabled = true\n").unwrap();
    assert_eq!(legacy.inews.collab_url, "");
    assert_eq!(legacy.cut.deliver_root, "");

    let mut cfg = Config::default();
    cfg.inews.collab_url = "https://collab.example.com/helper4".into();
    cfg.cut.deliver_root = r"\\nas\upload".into();
    let back = load_from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
    assert_eq!(back.inews.collab_url, "https://collab.example.com/helper4");
    assert_eq!(back.cut.deliver_root, r"\\nas\upload");
}

#[test]
fn export_and_import_template_share_rules_while_preserving_machine_local_state() {
    let mut source = Config::default();
    source.inews.server = "10.0.0.51".into();
    source.inews.collab_url = "https://moved.example.com/helper4".into();
    source.inews.collab_room = "room-2026".into();
    source.inews.auto_write = true;
    source.inews.observe_only = true;
    source.ui.open_collab_on_start = true;
    source.ui.auto_refresh_on_start = true;
    source.ui.theme = "warm-studio".into();
    source.import.default_folder = r"D:\local-import".into();
    source.evening.anchors = vec!["合成主播甲".into(), "合成主播乙".into()];
    source.cut.enabled = true;
    source.cut.root = r"F:\機台A剪輯".into();
    source.cut.program_dir = r"C:\custom\cutter".into();
    source.cut.python = r"C:\py\python.exe".into();
    source.cut.ffmpeg = r"C:\ff\ffmpeg.exe".into();
    source.cut.preview_dir = r"F:\tmp-pv".into();
    source.cut.recording_root = r"\\nas\ch04".into();
    source.cut.tape_dir = r"\\nas\2b".into();
    source.cut.rundown_url = "http://10.0.0.52/{d}RunDown.xml".into();
    source.cut.bar_png = r"\\nas\assets\bar.png".into();
    source.cut.deliver_root = r"\\nas\upload".into();

    let toml_text = export_template_toml(&source).unwrap();
    let exported = load_from_str(&toml_text).unwrap();
    // 匯出範本必須清掉本機角色與單機路徑，保留共用規則與共用位址
    assert!(!exported.inews.auto_write);
    assert!(!exported.inews.observe_only);
    assert!(!exported.ui.open_collab_on_start);
    assert!(!exported.ui.auto_refresh_on_start);
    assert!(exported.import.default_folder.is_empty());
    assert!(!exported.cut.enabled);
    assert_eq!(exported.cut.root, Config::default().cut.root);
    assert!(exported.cut.python.is_empty() && exported.cut.ffmpeg.is_empty());
    assert_eq!(exported.inews.server, "10.0.0.51");
    assert_eq!(exported.inews.collab_url, "https://moved.example.com/helper4");
    assert_eq!(exported.cut.deliver_root, r"\\nas\upload");

    // 匯入到另一台已設定好角色與本機路徑的機器：本機角色與單機路徑不該被蓋掉
    let mut target = Config::default();
    target.inews.auto_write = false;
    target.inews.observe_only = true;
    target.ui.open_collab_on_start = true;
    target.import.default_folder = r"C:\target-import".into();
    target.cut.enabled = true;
    target.cut.root = r"D:\機台B剪輯".into();
    target.cut.python = r"D:\py\python.exe".into();

    let merged = merge_imported_template(&target, &exported);
    assert_eq!(merged.inews.server, "10.0.0.51");
    assert_eq!(merged.inews.collab_url, "https://moved.example.com/helper4");
    assert_eq!(merged.inews.collab_room, "room-2026");
    assert_eq!(merged.evening.anchors, vec!["合成主播甲", "合成主播乙"]);
    assert_eq!(merged.cut.recording_root, r"\\nas\ch04");
    assert_eq!(merged.cut.deliver_root, r"\\nas\upload");
    assert!(!merged.inews.auto_write);
    assert!(merged.inews.observe_only);
    assert!(merged.ui.open_collab_on_start);
    assert_eq!(merged.import.default_folder, r"C:\target-import");
    assert!(merged.cut.enabled);
    assert_eq!(merged.cut.root, r"D:\機台B剪輯");
    assert_eq!(merged.cut.python, r"D:\py\python.exe");

    // 匯入一份剪輯位址空白的純文稿範本時，不應洗掉本機原本的剪輯共用位址
    let script_only = Config::default();
    let merged_again = merge_imported_template(&merged, &script_only);
    assert_eq!(merged_again.cut.recording_root, r"\\nas\ch04");
    assert_eq!(merged_again.cut.deliver_root, r"\\nas\upload");
}

#[test]
fn validate_endpoint_fields_rejects_ftp_control_chars_and_invalid_gemini_model() {
    let base = Config::default();
    assert!(validate_endpoint_fields(&base).is_ok());

    for bad in ["192.0.2.1\r\nQUIT", "inews\nnoop", "inews\0bad"] {
        let mut cfg = base.clone();
        cfg.inews.server = bad.into();
        assert!(validate_endpoint_fields(&cfg).is_err(), "server 含控制字元應被拒：{bad:?}");

        let mut cfg = base.clone();
        cfg.inews.root = format!("51新聞台.{bad}");
        assert!(validate_endpoint_fields(&cfg).is_err(), "root 含控制字元應被拒：{bad:?}");

        let mut cfg = base.clone();
        cfg.inews.queue = bad.into();
        assert!(validate_endpoint_fields(&cfg).is_err(), "queue 含控制字元應被拒：{bad:?}");

        let mut cfg = base.clone();
        cfg.inews.prelist_queue = bad.into();
        assert!(validate_endpoint_fields(&cfg).is_err(), "prelist_queue 含控制字元應被拒：{bad:?}");

        let mut cfg = base.clone();
        cfg.evening.inews_show = bad.into();
        assert!(validate_endpoint_fields(&cfg).is_err(), "evening.inews_show 含控制字元應被拒：{bad:?}");
    }

    for good_model in ["gemini-3.5-flash-lite", "gemini-2.5-flash", "gemini-1.5-pro_002"] {
        let mut cfg = base.clone();
        cfg.gemini.model = good_model.into();
        assert!(validate_endpoint_fields(&cfg).is_ok(), "合法模型應通過：{good_model}");
    }

    for bad_model in ["", "   ", "gemini-2.5/../../evil", "gemini?key=1", "gemini#frag", "gemini 2.5", "gemini\r\n", ".hidden", "a..b"] {
        let mut cfg = base.clone();
        cfg.gemini.model = bad_model.into();
        assert!(validate_endpoint_fields(&cfg).is_err(), "不合法模型名稱應被拒：{bad_model:?}");
    }
}
