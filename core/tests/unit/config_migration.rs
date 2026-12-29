use super::*;

/// A config as written by v0.1.2: no version field, and list fields holding the
/// older, narrower defaults.
fn legacy_toml() -> &'static str {
    r#"
[filter]
allowed_styles = ["SOT", "短sot", "LIVE", "海神", "閃電", "旋風", "4G", "TEL", "電連"]
blocked_styles = ["BS", "SO"]
excluded_slug_suffixes = ["SOU"]
flag_styles = ["TEL", "電連"]
title_tag_pattern = '^\[BAR_.*大\]$'

[markers]
refresh_keywords = ["抓新"]

[import]
default_folder = 'G:\some\folder'

[ui]
theme = "warm"
"#
}

#[test]
fn new_default_list_entries_reach_a_config_written_before_they_existed() {
    // Without migration a saved list shadows the default completely, so shipping
    // wider defaults would silently never reach anyone who has a config file.
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    assert!(!cfg.filter.allowed_styles.iter().any(|s| s == "SNG"));
    assert!(!cfg.markers.refresh_keywords.iter().any(|s| s == "抓"));

    assert!(migrate(&mut cfg), "a legacy config needs migrating");

    for style in ["SNG", "推播", "連線", "SLIVE", "SL"] {
        assert!(cfg.filter.allowed_styles.iter().any(|s| s == style), "missing {style}");
    }
    assert!(cfg.markers.refresh_keywords.iter().any(|s| s == "抓"));
    assert!(cfg.filter.slug_style_terms.iter().any(|s| s == "推播"));
}

#[test]
fn a_config_file_predating_slug_style_terms_still_loads() {
    // FilterConfig's fields are not individually `#[serde(default)]`, so a new
    // field without its own default would make every existing config.toml fail
    // to parse — the app would come up with factory settings.
    let cfg = load_from_str(legacy_toml()).unwrap();
    assert_eq!(
        cfg.filter.slug_style_terms,
        vec!["推播".to_string(), "推稿標=推播".to_string(), "SLIVE".to_string(), "SL".to_string(), "連線".to_string()]
    );
    assert_eq!(cfg.filter.blocked_note_terms, vec!["預告".to_string()]);
}

#[test]
fn migration_preserves_the_users_own_settings_and_additions() {
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    cfg.filter.allowed_styles.push("自訂樣式".into());
    migrate(&mut cfg);

    assert_eq!(cfg.ui.theme, "warm", "theme must survive");
    assert_eq!(cfg.import.default_folder, r"G:\some\folder", "folder must survive");
    assert!(cfg.filter.allowed_styles.iter().any(|s| s == "自訂樣式"), "user entry must survive");
    assert!(cfg.filter.allowed_styles.iter().any(|s| s == "SOT"), "original entry must survive");
}

#[test]
fn migration_is_idempotent_and_does_not_run_twice() {
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    assert!(migrate(&mut cfg));
    let after_first = cfg.filter.allowed_styles.clone();

    assert!(!migrate(&mut cfg), "already-current config must not migrate again");
    assert_eq!(cfg.filter.allowed_styles, after_first, "no duplicate entries");
}

#[test]
fn a_saved_full_width_marker_label_is_rewritten_to_half_width() {
    // The labels are scalar strings, so nothing else in `migrate` can reach them:
    // without this, anyone who has opened the settings page keeps 【勿上網】.
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    cfg.annotations.no_upload_label = "【勿上網】".into();
    cfg.annotations.copyright_label = "【版權問題】".into();
    cfg.annotations.allowed_upload_label = "【可上網】".into();
    migrate(&mut cfg);
    assert_eq!(cfg.annotations.no_upload_label, "(勿上網)");
    assert_eq!(cfg.annotations.copyright_label, "(版權問題)");
    assert_eq!(cfg.annotations.allowed_upload_label, "(可上網)");
}

#[test]
fn the_old_bar_only_title_fallback_is_widened_but_a_custom_one_is_kept() {
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    cfg.filter.title_tag_fallback_pattern = LEGACY_TITLE_TAG_FALLBACK_PATTERN.into();
    migrate(&mut cfg);
    assert_eq!(cfg.filter.title_tag_fallback_pattern, default_title_tag_fallback_pattern());

    let mut custom = load_from_str(legacy_toml()).unwrap();
    custom.filter.title_tag_fallback_pattern = r"^\[自訂\]$".into();
    migrate(&mut custom);
    assert_eq!(custom.filter.title_tag_fallback_pattern, r"^\[自訂\]$");
}

#[test]
fn a_hand_typed_marker_label_survives_migration() {
    let mut cfg = load_from_str(legacy_toml()).unwrap();
    cfg.annotations.no_upload_label = "★禁上網★".into();
    migrate(&mut cfg);
    assert_eq!(cfg.annotations.no_upload_label, "★禁上網★");
}

#[test]
fn a_freshly_defaulted_config_is_already_current() {
    let mut cfg = Config { config_version: CURRENT_CONFIG_VERSION, ..Default::default() };
    assert!(!migrate(&mut cfg));
}

#[test]
fn a_config_file_predating_the_evening_section_gets_its_defaults() {
    let cfg = load_from_str(legacy_toml()).unwrap();
    assert_eq!(cfg.evening.anchors, vec!["吳宇舒".to_string(), "房業涵".to_string()]);
    assert!(cfg.evening.no_online_markers.iter().any(|m| m == "(勿上網)"));
}

/// A config as written by v0.2.9 (version 6), with some settings the user changed.
fn v6_toml() -> String {
    let mut cfg = Config { config_version: 6, ..Default::default() };
    cfg.ui.theme = "dark".into();
    cfg.import.default_folder = r"D:\iNews".into();
    cfg.filter.allowed_styles.push("自訂樣式".into());
    cfg.gemini.max_per_run = 7;
    let mut s = toml::to_string_pretty(&cfg).unwrap();
    // v0.2.9 had no [inews] section at all.
    let at = s.find("[inews]").unwrap();
    s.truncate(at);
    s
}

#[test]
fn a_version_6_config_loads_with_inews_defaults_and_keeps_its_settings() {
    let mut cfg = load_from_str(&v6_toml()).unwrap();
    assert_eq!(cfg.inews.server, "inews");
    assert_eq!(cfg.inews.root, "51新聞台.SHOWS");
    assert_eq!(cfg.inews.queue, "ONAIR");
    assert_eq!(cfg.inews.poll_seconds, 10);
    assert!(!cfg.inews.auto_write, "confirm mode is the default");
    assert_eq!(cfg.inews.divider_format, "==== {hh} ====");

    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    assert_eq!(cfg.ui.theme, "dark");
    assert_eq!(cfg.import.default_folder, r"D:\iNews");
    assert_eq!(cfg.gemini.max_per_run, 7);
    assert!(cfg.filter.allowed_styles.iter().any(|s| s == "自訂樣式"));
    assert_eq!(cfg.filter.allowed_styles.iter().filter(|s| *s == "SOT").count(), 1);
}

#[test]
fn a_partial_inews_section_keeps_what_is_there_and_defaults_the_rest() {
    let s = format!("{}\n[inews]\nserver = \"192.0.2.2\"\ndivider_position = \"before\"\n", v6_toml());
    let cfg = load_from_str(&s).unwrap();
    assert_eq!(cfg.inews.server, "192.0.2.2");
    assert_eq!(cfg.inews.divider_position, DividerPosition::Before);
    assert_eq!(cfg.inews.queue, "ONAIR");
    assert_eq!(cfg.inews.lead_minutes, 5);
}

#[test]
fn a_v030_inews_section_keeps_its_values_and_gains_the_v031_settings() {
    // A full [inews] section as v0.3.0 saved it: none of the v0.3.1 keys.
    let s = format!(
        "{}\n[inews]\nserver = \"192.0.2.2\"\nport = 21\nroot = \"51新聞台.SHOWS\"\nqueue = \"ONAIR\"\n\
         poll_seconds = 15\nlead_minutes = 4\ninclude_floated = false\ncutoff_preview_keyword = \"預告\"\n\
         cutoff_page_prefix = \"=\"\ndivider_format = \"=== {{hh}} ===\"\ndivider_position = \"after\"\n\
         auto_write = true\nfill_computed_time = true\n",
        v6_toml()
    );
    let mut cfg = load_from_str(&s).unwrap();
    cfg.config_version = CURRENT_CONFIG_VERSION;
    assert!(!migrate(&mut cfg), "new keys come from serde defaults, no migration needed");
    assert_eq!(cfg.inews.poll_seconds, 15);
    assert_eq!(cfg.inews.lead_minutes, 4);
    assert_eq!(cfg.inews.divider_format, "=== {hh} ===");
    assert!(cfg.inews.auto_write);
    assert_eq!(cfg.inews.slot_spans.get("1200").map(String::as_str), Some("1400"));
    assert_eq!(cfg.inews.slot_spans.get("1800").map(String::as_str), Some("2000"));
    assert_eq!(cfg.inews.sweep_delay_minutes, 5, "沒寫的欄位用預設值（11/21 起 5 分鐘）");
    assert!(!cfg.inews.cutoff_by_marker);
    // And it round-trips with the new keys.
    let back = load_from_str(&toml::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(back.inews.slot_spans, cfg.inews.slot_spans);
}

#[test]
fn a_version_8_config_gains_the_2000_span_and_keeps_its_own_spans() {
    let mut old = Config { config_version: 8, ..Default::default() };
    old.inews.slot_spans = [("1200", "1400"), ("1800", "2000")]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    old.punctuation.dot_to_enumeration = true;
    let text = toml::to_string(&old).unwrap().replace("title_dot_to_enumeration = false\n", "");
    assert!(!text.contains("title_dot_to_enumeration"));
    let mut cfg = load_from_str(&text).unwrap();
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.inews.slot_spans.get("2000").map(String::as_str), Some("2200"));
    assert_eq!(cfg.inews.slot_spans.len(), 3);
    assert!(cfg.punctuation.dot_to_enumeration, "內文照舊轉頓號");
    assert!(!cfg.punctuation.title_dot_to_enumeration, "標題保留 .");
    assert!(cfg.inews.off_air_on_empty);
    assert_eq!(cfg.inews.programs.get("關鍵KS").map(String::as_str), Some("關鍵時刻"));

    // 使用者自己改過 2000 的跨節就不動。
    let mut custom = old.clone();
    custom.inews.slot_spans.insert("2000".into(), "2300".into());
    assert!(migrate(&mut custom));
    assert_eq!(custom.inews.slot_spans.get("2000").map(String::as_str), Some("2300"));
}

#[test]
fn missing_sections_fall_back_to_defaults_without_migration() {
    // The legacy file has no [annotations] and no [clean]; serde fills them in.
    let cfg = load_from_str(legacy_toml()).unwrap();
    assert_eq!(cfg.annotations.no_upload_label, "(勿上網)");
    assert!(cfg.clean.strip_marker_symbols);
}

#[test]
fn an_older_config_gains_the_real_live_style() {
    // 只有「開過設定頁、把清單存下來」的人會卡住：存下來的 allowed_styles 會整個
    // 蓋掉新預設，所以新樣式一定要靠 migrate 的 union 才進得去。
    let mut old = Config { config_version: CURRENT_CONFIG_VERSION - 1, ..Default::default() };
    old.filter.allowed_styles.retain(|s| s != "真連");
    old.filter.allowed_styles.push("自訂樣式".into());

    assert!(migrate(&mut old));
    assert!(old.filter.allowed_styles.iter().any(|s| s == "真連"), "真連 沒有被補進去");
    assert!(old.filter.allowed_styles.iter().any(|s| s == "自訂樣式"), "使用者自己加的要留著");
    assert_eq!(crate::clean::classify_style("真連", &old.filter), crate::model::StyleClass::Allowed);
    // 全形寫法、前後空白都要認得，跟其他樣式同一套折疊規則。
    assert_eq!(crate::clean::classify_style(" 真連 ", &old.filter), crate::model::StyleClass::Allowed);
}

#[test]
fn a_version_7_config_gains_the_v032_styles_and_keeps_the_users_own() {
    // v0.3.1 as saved on disk: the old narrower lists, slug_keep_terms (removed in
    // v0.3.2), a style the user added themselves, and none of the new settings.
    let mut old = Config { config_version: 7, ..Default::default() };
    old.filter.allowed_styles.retain(|s| !["電聯", "DL", "DLIVE", "直進"].contains(&s.as_str()));
    old.filter.allowed_styles.push("自訂樣式".into());
    old.filter.blocked_styles = vec!["BS".into(), "SO".into(), "自訂擋掉".into()];
    old.filter.flag_styles = vec!["TEL".into(), "電連".into()];
    old.annotations.latest_styles.retain(|s| !["DL", "DLIVE", "直進"].contains(&s.as_str()));
    old.inews.poll_seconds = 20;
    let mut s = toml::to_string_pretty(&old).unwrap();
    for key in ["force_pass_slug_prefixes", "blank_style_timecode_pass", "broadcast_day_start", "auto_date_header",
        "cross_day_title_match", "hold_after_open_live", "open_live_max_minutes"]
    {
        s = s.lines().filter(|l| !l.starts_with(key)).collect::<Vec<_>>().join("\n");
    }
    s = s.replace("[filter]\n", "[filter]\nslug_keep_terms = [\"專\"]\n");
    // Drop the ambiguous_styles table entirely.
    let cut_from = s.find("[filter.ambiguous_styles").unwrap();
    let cut_to = s[cut_from..].find("\n[clean]").map(|i| cut_from + i).unwrap();
    s.replace_range(cut_from..cut_to, "");

    let mut cfg = load_from_str(&s).unwrap();
    assert!(cfg.filter.blank_style_timecode_pass);
    assert_eq!(cfg.filter.force_pass_slug_prefixes, vec!["專".to_string()]);
    assert_eq!(cfg.filter.ambiguous_styles["D"].live_style, "DLIVE");
    assert_eq!(cfg.inews.broadcast_day_start, "02:00");
    assert!(cfg.inews.auto_date_header && cfg.inews.cross_day_title_match && cfg.inews.hold_after_open_live);
    assert_eq!(cfg.inews.open_live_max_minutes, 30);

    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    for style in ["電聯", "DL", "DLIVE", "直進", "自訂樣式"] {
        assert!(cfg.filter.allowed_styles.iter().any(|s| s == style), "allowed missing {style}");
    }
    for style in ["乾稿", "DRY", "改BS", "SOBS", "PROMO", "片頭", "自訂擋掉"] {
        assert!(cfg.filter.blocked_styles.iter().any(|s| s == style), "blocked missing {style}");
    }
    assert!(cfg.filter.flag_styles.iter().any(|s| s == "電聯"));
    for style in ["DL", "DLIVE", "直進"] {
        assert!(cfg.annotations.latest_styles.iter().any(|s| s == style), "latest missing {style}");
    }
    assert_eq!(cfg.inews.poll_seconds, 20);
    assert_eq!(cfg.filter.blocked_styles.iter().filter(|s| *s == "BS").count(), 1);
}

#[test]
fn a_version_10_config_gains_time_correction_and_keeps_its_settings() {
    let mut old = Config { config_version: 10, ..Default::default() };
    old.inews.poll_seconds = 30;
    old.inews.server = "192.0.2.2".into();
    old.filter.slug_style_terms.push("自訂詞".into());
    let s: String = toml::to_string_pretty(&old)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("correct_time"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut cfg = load_from_str(&s).unwrap();
    assert!(cfg.inews.correct_time);
    assert_eq!(cfg.inews.correct_time_stable_rounds, 2);
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    assert_eq!(cfg.inews.poll_seconds, 30);
    assert_eq!(cfg.inews.server, "192.0.2.2");
    assert!(cfg.filter.slug_style_terms.iter().any(|t| t == "自訂詞"));
    assert_eq!(cfg.filter.blank_style_body_pass_terms, vec!["氣象".to_string()]);
    assert_eq!(cfg.inews.correct_time_max_delta_minutes, 10);
}

#[test]
fn a_version_12_config_gains_the_rundown_guard_and_keeps_its_settings() {
    let mut old = Config { config_version: CURRENT_CONFIG_VERSION - 1, ..Default::default() };
    old.inews.poll_seconds = 30;
    old.inews.correct_time_max_delta_minutes = 7;
    let guard_keys = ["write_stable_rounds", "anomaly_", "recheck_interval_minutes"];
    let s: String = toml::to_string_pretty(&old)
        .unwrap()
        .lines()
        .filter(|l| !guard_keys.iter().any(|k| l.starts_with(k)))
        .collect::<Vec<_>>()
        .join("\n");

    let mut cfg = load_from_str(&s).unwrap();
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    assert_eq!(cfg.inews.poll_seconds, 30);
    assert_eq!(cfg.inews.correct_time_max_delta_minutes, 7);
    assert_eq!(cfg.inews.write_stable_rounds, 2);
    assert_eq!(cfg.inews.anomaly_threshold_seconds, 120);
    assert_eq!(cfg.inews.anomaly_quiet_rounds, 2);
    assert_eq!(cfg.inews.anomaly_max_cooldown_minutes, 5);
    assert_eq!(cfg.inews.recheck_interval_minutes, 30);
    assert!(cfg.inews.unknown_review && cfg.inews.unknown_review_sound);
}

#[test]
fn a_version_17_config_gains_evening_weather_and_non_sot_exclusions() {
    let mut old = Config { config_version: 17, ..Default::default() };
    old.evening.blocked_styles = vec!["SL".into(), "自訂樣式".into()];
    old.evening.excluded_terms = vec!["專".into(), "自訂詞".into()];
    let s = toml::to_string_pretty(&old).unwrap();

    let mut cfg = load_from_str(&s).unwrap();
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    for style in ["SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭", "自訂樣式"] {
        assert!(cfg.evening.blocked_styles.iter().any(|x| x == style), "missing blocked style {style}");
    }
    assert_eq!(cfg.evening.blocked_styles.iter().filter(|x| *x == "SL").count(), 1);
    for term in ["專", "氣象", "自訂詞"] {
        assert!(cfg.evening.excluded_terms.iter().any(|x| x == term), "missing excluded term {term}");
    }
    assert_eq!(cfg.evening.excluded_terms.iter().filter(|x| *x == "專").count(), 1);
    assert!(!migrate(&mut cfg), "migration is idempotent");
}

#[test]
fn old_toml_without_observe_only_defaults_to_false() {
    let s = r#"
[inews]
auto_write = true
poll_seconds = 30
"#;
    let cfg = load_from_str(s).unwrap();
    assert!(cfg.inews.auto_write);
    assert!(!cfg.inews.observe_only);
}

#[test]
fn a_version_18_config_gains_nod_suffix_and_shorter_cooldown_while_preserving_custom() {
    let mut old = Config { config_version: 18, ..Default::default() };
    old.filter.excluded_slug_suffixes = vec!["SOU".into(), "自訂尾綴".into()];
    old.inews.anomaly_quiet_rounds = 3;
    old.inews.anomaly_max_cooldown_minutes = 15;
    let s = toml::to_string_pretty(&old).unwrap();

    let mut cfg = load_from_str(&s).unwrap();
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    for suf in ["SOU", "自訂尾綴", "點頭"] {
        assert!(cfg.filter.excluded_slug_suffixes.iter().any(|x| x == suf), "missing suffix {suf}");
    }
    assert_eq!(cfg.inews.anomaly_quiet_rounds, 2);
    assert_eq!(cfg.inews.anomaly_max_cooldown_minutes, 5);
    assert!(!migrate(&mut cfg), "migration is idempotent");

    // 已自訂冷卻數值的 v18 設定不覆蓋
    let mut custom = Config { config_version: 18, ..Default::default() };
    custom.inews.anomaly_quiet_rounds = 4;
    custom.inews.anomaly_max_cooldown_minutes = 10;
    let s2 = toml::to_string_pretty(&custom).unwrap();
    let mut cfg2 = load_from_str(&s2).unwrap();
    assert!(migrate(&mut cfg2));
    assert_eq!(cfg2.inews.anomaly_quiet_rounds, 4);
    assert_eq!(cfg2.inews.anomaly_max_cooldown_minutes, 10);
}

#[test]
fn nod_weather_slive_with_empty_body_is_excluded_by_default_suffix() {
    let cfg = Config::default();
    let text = "新聞名稱(標題): 合成氣象點頭\n樣式: slive\n累積時間: 21:21:42\n編輯備註: 18.21共用\n\n[BAR]\nT2\n";
    let outcome = crate::process_text("合成氣象點頭.txt", text, &cfg);
    assert!(
        matches!(outcome, crate::model::Outcome::ParseFailed { .. }),
        "點頭字尾應在氣象無內文放行前就被排除，實際：{outcome:?}"
    );
}

#[test]
fn a_version_19_config_gains_default_slug_title_prefixes_while_preserving_custom() {
    let mut old = Config { config_version: 19, ..Default::default() };
    old.annotations.slug_title_prefixes = vec!["自訂主播=【自訂氣象】".into()];
    let s = toml::to_string_pretty(&old).unwrap();

    let mut cfg = load_from_str(&s).unwrap();
    assert!(migrate(&mut cfg));
    assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
    assert!(cfg.annotations.slug_title_prefixes.iter().any(|x| x == "淑麗=【淑麗氣象】"));
    assert!(cfg.annotations.slug_title_prefixes.iter().any(|x| x == "自訂主播=【自訂氣象】"));
    assert!(!migrate(&mut cfg), "migration is idempotent");
}
