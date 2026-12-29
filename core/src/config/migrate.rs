use super::{Config, CURRENT_CONFIG_VERSION};

/// The fallback shipped before v0.2.4, which only knew plain `[BAR]`.
pub(super) const LEGACY_TITLE_TAG_FALLBACK_PATTERN: &str = r"^\[BAR\]$";

/// Merge missing default list entries without overwriting user additions (`#[serde(default)]` covers new sections/scalars).
pub fn migrate(cfg: &mut Config) -> bool {
    if cfg.config_version >= CURRENT_CONFIG_VERSION {
        return false;
    }

    let defaults = Config::default();
    for (current, def) in [
        (&mut cfg.filter.allowed_styles, &defaults.filter.allowed_styles),
        (&mut cfg.markers.refresh_keywords, &defaults.markers.refresh_keywords),
        (&mut cfg.filter.slug_style_terms, &defaults.filter.slug_style_terms),
        (&mut cfg.filter.blocked_styles, &defaults.filter.blocked_styles),
        (&mut cfg.filter.excluded_slug_suffixes, &defaults.filter.excluded_slug_suffixes),
        (&mut cfg.filter.flag_styles, &defaults.filter.flag_styles),
        (&mut cfg.annotations.latest_styles, &defaults.annotations.latest_styles),
        (&mut cfg.annotations.slug_title_prefixes, &defaults.annotations.slug_title_prefixes),
        (&mut cfg.filter.force_pass_slug_prefixes, &defaults.filter.force_pass_slug_prefixes),
        (&mut cfg.filter.video_id_styles, &defaults.filter.video_id_styles),
        (&mut cfg.filter.blank_style_body_pass_terms, &defaults.filter.blank_style_body_pass_terms),
        (&mut cfg.filter.no_body_pass_terms, &defaults.filter.no_body_pass_terms),
        (&mut cfg.evening.no_online_markers, &defaults.evening.no_online_markers),
        (&mut cfg.evening.blocked_styles, &defaults.evening.blocked_styles),
        (&mut cfg.evening.excluded_terms, &defaults.evening.excluded_terms),
    ] {
        for d in def {
            if !current.iter().any(|c| c.eq_ignore_ascii_case(d)) {
                current.push(d.clone());
            }
        }
    }

    // Rewrite scalar defaults only if still matching legacy defaults so custom user labels survive.
    let retag = |current: &mut String, was: &str, now: &str| {
        if current.trim() == was {
            *current = now.to_string();
        }
    };
    retag(&mut cfg.annotations.no_upload_label, "【勿上網】", &defaults.annotations.no_upload_label);
    retag(&mut cfg.annotations.copyright_label, "【版權問題】", &defaults.annotations.copyright_label);
    retag(&mut cfg.annotations.allowed_upload_label, "【可上網】", &defaults.annotations.allowed_upload_label);
    retag(&mut cfg.filter.title_tag_fallback_pattern, LEGACY_TITLE_TAG_FALLBACK_PATTERN, &defaults.filter.title_tag_fallback_pattern);

    // Map entries need explicit insertion since serde doesn't merge into non-empty saved maps.
    if cfg.config_version < 9 {
        cfg.inews.slot_spans.entry("2000".into()).or_insert_with(|| "2200".into());
    }
    // v19: 90 秒輪詢下舊預設 3 輪／15 分鐘過長，仍維持舊預設者自動下修為 2 輪／5 分鐘（自訂值保留）。
    if cfg.config_version < 19 {
        if cfg.inews.anomaly_quiet_rounds == 3 {
            cfg.inews.anomaly_quiet_rounds = defaults.inews.anomaly_quiet_rounds;
        }
        if cfg.inews.anomaly_max_cooldown_minutes == 15 {
            cfg.inews.anomaly_max_cooldown_minutes = defaults.inews.anomaly_max_cooldown_minutes;
        }
    }

    cfg.config_version = CURRENT_CONFIG_VERSION;
    true
}
