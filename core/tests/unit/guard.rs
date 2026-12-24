use super::*;

const CFG: GuardConfig = GuardConfig { stable_rounds: 2, threshold: 120, quiet_rounds: 3, max_cooldown: 15 * 60 };

fn t(s: &str) -> i64 {
    let p: Vec<i64> = s.split(':').map(|x| x.parse().unwrap()).collect();
    p[0] * 3600 + p[1] * 60 + p[2]
}

/// (key, 累積時間) 的 rundown，`now` 之前的算已播出。
fn rows(list: &[(&str, &str)], now: &str) -> Vec<RowObs> {
    list.iter().map(|(k, c)| RowObs { key: k.to_string(), slug: k.to_string(), cume: t(c), aired: t(c) <= t(now) }).collect()
}

/// 11/9 1200 的簡化版：A～E 已播出到 12:43，M1～M3 排在後面還沒播。
fn normal() -> Vec<(&'static str, &'static str)> {
    vec![
        ("A", "12:01:55"),
        ("B", "12:08:49"),
        ("C", "12:19:18"),
        ("D", "12:33:56"),
        ("E", "12:43:05"),
        ("M1", "12:52:00"),
        ("M2", "12:54:13"),
        ("M3", "12:58:33"),
    ]
}

/// 搬稿那一分鐘：M1～M3 跑到 12:15～12:24。
fn moved() -> Vec<(&'static str, &'static str)> {
    vec![
        ("A", "12:01:55"),
        ("B", "12:08:49"),
        ("M1", "12:15:02"),
        ("M2", "12:17:15"),
        ("M3", "12:21:35"),
        ("C", "12:24:23"),
        ("D", "12:30:00"),
        ("E", "12:35:46"),
    ]
}

fn warm(g: &mut Guard) {
    g.step("1200", &rows(&normal(), "12:43:20"), t("12:43:20"), &CFG);
    g.step("1200", &rows(&normal(), "12:44:20"), t("12:44:20"), &CFG);
}

#[test]
fn a_new_story_waits_one_round_before_it_is_written() {
    let mut g = Guard::default();
    warm(&mut g);
    let mut list = normal();
    list.insert(5, ("F", "12:44:50"));
    let s = g.step("1200", &rows(&list, "12:45:20"), t("12:45:20"), &CFG);
    assert_eq!(s.holds.get("F"), Some(&Hold::Confirm));
    assert!(s.anomaly.is_none() && !s.cooling);
    assert!(!s.holds.contains_key("E"));
    let s = g.step("1200", &rows(&list, "12:46:20"), t("12:46:20"), &CFG);
    assert!(!s.holds.contains_key("F"));
}

#[test]
fn a_story_aired_for_one_round_only_is_never_released() {
    let mut g = Guard::default();
    let cfg = GuardConfig { threshold: 600, ..CFG }; // 不讓異常偵測搶先擋下
    g.step("1200", &rows(&normal(), "12:43:20"), t("12:43:20"), &cfg);
    g.step("1200", &rows(&normal(), "12:44:20"), t("12:44:20"), &cfg);
    let mut list = normal();
    list[5].1 = "12:44:10";
    let s = g.step("1200", &rows(&list, "12:45:20"), t("12:45:20"), &cfg);
    assert_eq!(s.holds.get("M1"), Some(&Hold::Confirm));
    let s = g.step("1200", &rows(&normal(), "12:46:20"), t("12:46:20"), &cfg);
    assert!(!s.holds.contains_key("M1"), "not aired any more, so not offered at all");
}

#[test]
fn the_1109_1245_round_is_an_anomaly_and_its_stories_are_suspects() {
    let mut g = Guard::default();
    warm(&mut g);
    let s = g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    let why = s.anomaly.clone().expect("anomaly");
    assert!(why.contains("倒退"), "{why}");
    assert!(why.contains("3 則新播出的稿"), "{why}");
    assert!(s.cooling);
    for k in ["M1", "M2", "M3"] {
        assert_eq!(s.holds.get(k), Some(&Hold::Suspect), "{k}");
    }
    assert_eq!(s.holds.get("A"), Some(&Hold::Cooldown));
    assert_eq!(s.new_suspects.len(), 3);
    let listed: Vec<&str> = g.suspects().iter().map(|x| x.slug.as_str()).collect();
    assert_eq!(listed, ["M1", "M2", "M3"]);

    // 下一輪製作人重設好了：M1～M3 回到後面，不再可疑。時間整段跳回去，這一輪
    // 本身也算異常，之後再穩定 3 輪才恢復。
    let s = g.step("1200", &rows(&normal(), "12:46:20"), t("12:46:20"), &CFG);
    assert!(s.cooling && s.anomaly.is_some());
    assert!(!g.is_suspect("M1"));
    for m in 47..=48 {
        let now = format!("12:{m}:20");
        assert!(g.step("1200", &rows(&normal(), &now), t(&now), &CFG).cooling);
    }
    let s = g.step("1200", &rows(&normal(), "12:49:20"), t("12:49:20"), &CFG);
    assert!(!s.cooling);
    assert!(s.released.unwrap().contains("連續 3 輪穩定"));
    assert!(s.holds.is_empty());
}

#[test]
fn a_long_move_keeps_the_stories_suspect_after_the_cooldown_ends() {
    let mut g = Guard::default();
    warm(&mut g);
    // 製作人一直沒重設：錯的時間穩定地留著。
    let mut s = g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    for m in 46..=49 {
        let now = format!("12:{m}:20");
        s = g.step("1200", &rows(&moved(), &now), t(&now), &CFG);
    }
    assert!(!s.cooling, "3 quiet rounds end the cooldown");
    assert_eq!(s.holds.get("M2"), Some(&Hold::Suspect), "but never releases the suspects");
    assert!(!s.holds.contains_key("A"));

    // 補掃時也照樣擋。
    assert!(g.hold_suspect("1200", "M2", t("12:17:15"), CFG.threshold));
    // 真的播到它（時間推進到 12:43:05 之後）就放行。
    assert!(!g.hold_suspect("1200", "M2", t("12:50:00"), CFG.threshold));
    assert!(!g.is_suspect("M2"));
}

#[test]
fn a_suspect_is_released_once_it_really_airs() {
    let mut g = Guard::default();
    warm(&mut g);
    g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    assert!(g.is_suspect("M1"));
    // 重設後 M1 排在 12:52，12:53 真的播出。
    let s = g.step("1200", &rows(&normal(), "12:53:00"), t("12:53:00"), &CFG);
    assert!(!g.is_suspect("M1"));
    assert_eq!(s.holds.get("M1"), Some(&Hold::Cooldown));
}

#[test]
fn the_cooldown_has_a_ceiling() {
    let mut g = Guard::default();
    warm(&mut g);
    let mut s = g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    // 每一輪都在亂動。
    for m in 0..16 {
        let now = t("12:46:20") + m * 60;
        let list = if m % 2 == 0 { normal() } else { moved() };
        let r: Vec<RowObs> =
            list.iter().map(|(k, c)| RowObs { key: k.to_string(), slug: k.to_string(), cume: t(c), aired: t(c) <= now }).collect();
        s = g.step("1200", &r, now, &CFG);
        if s.expired {
            break;
        }
    }
    assert!(s.expired && !s.cooling);
    assert!(s.released.unwrap().contains("15 分鐘"));
}

#[test]
fn an_aired_story_moved_away_and_back_is_not_a_suspect() {
    let mut g = Guard::default();
    warm(&mut g);
    // D（12:33:56 播過）被拖到最後面，變成還沒播。
    let away = vec![("A", "12:01:55"), ("B", "12:08:49"), ("C", "12:19:18"), ("E", "12:33:56"), ("D", "12:52:00")];
    g.step("1200", &rows(&away, "12:45:20"), t("12:45:20"), &CFG);
    // 又被拖回原位：這一輪「才又變成已播出」，但它本來就播過。
    let s = g.step("1200", &rows(&normal(), "12:46:20"), t("12:46:20"), &CFG);
    assert!(s.new_suspects.is_empty(), "{:?}", s.new_suspects);
    assert_ne!(s.holds.get("D"), Some(&Hold::Suspect));
}

/// 11/9 15:23 1500 的形狀（slug 換成合成的）：時間一秒都沒動，只是一列換成新存的稿
/// （同 slug、新 ID），再多一個長度 0 的空白列。
fn swap_rounds() -> (Vec<RowObs>, Vec<RowObs>) {
    let row = |k: &str, slug: &str, c: &str, aired: bool| RowObs { key: k.into(), slug: slug.into(), cume: t(c), aired };
    let before = vec![
        row("P", "拍合成1500", "15:00:27", true),
        row("R-old", "里長合成1430", "15:01:16", true),
        row("H", "火車合成1200", "15:02:53", true),
        row("Q", "撤合成1800", "15:09:52", true),
        row("CM3", "=====CM3=====", "15:20:57", true),
        row("N", "番茄合成1420", "15:23:44", false),
    ];
    let after = vec![
        row("P", "拍合成1500", "15:00:27", true),
        row("R-new", "里長合成1430", "15:01:16", true),
        row("H", "火車合成1200", "15:02:53", true),
        row("BLANK", "", "15:09:52", true),
        row("Q", "撤合成1800", "15:09:52", true),
        row("CM3", "=====CM3=====", "15:20:57", true),
        row("N", "番茄合成1420", "15:23:44", false),
    ];
    (before, after)
}

#[test]
fn a_story_swapped_for_a_new_copy_and_a_zero_length_row_are_not_an_anomaly() {
    let (before, after) = swap_rounds();
    let mut g = Guard::default();
    g.step("1500", &before, t("15:21:31"), &CFG);
    g.step("1500", &before, t("15:22:31"), &CFG);
    let s = g.step("1500", &after, t("15:23:32"), &CFG);
    assert!(s.anomaly.is_none(), "{:?}", s.anomaly);
    assert!(!s.cooling && s.new_suspects.is_empty() && g.suspects().is_empty());
    // 新 ID 是新的一則：照一般流程等一輪確認（文件裡已經有了，比對會擋重複寫入）。
    assert_eq!(s.holds.get("R-new"), Some(&Hold::Confirm));
    assert_eq!(s.holds.get("P"), None);
}

#[test]
fn a_swap_to_a_different_slug_is_still_suspect() {
    // 換上去的是別的 slug、而且有長度：跟搬稿分不出來，照樣擋。
    let (before, mut after) = swap_rounds();
    after[1].slug = "別的合成1500".into();
    after.remove(3);
    let mut g = Guard::default();
    g.step("1500", &before, t("15:21:31"), &CFG);
    let s = g.step("1500", &after, t("15:23:32"), &CFG);
    assert!(s.anomaly.is_some());
    assert_eq!(s.holds.get("R-new"), Some(&Hold::Suspect));
}

#[test]
fn normal_progress_with_small_retimes_is_not_an_anomaly() {
    let mut g = Guard::default();
    let list = normal();
    let mut now = t("12:40:00");
    for i in 0..10 {
        // 每一輪已播出的稿時間都動個 ±40 秒（改長度），現在時間往前走。
        let jitter = if i % 2 == 0 { 40 } else { -40 };
        let r: Vec<RowObs> = list
            .iter()
            .map(|(k, c)| RowObs { key: k.to_string(), slug: k.to_string(), cume: t(c) + jitter, aired: t(c) + jitter <= now })
            .collect();
        let s = g.step("1200", &r, now, &CFG);
        assert!(s.anomaly.is_none(), "round {i}: {:?}", s.anomaly);
        now += 60;
    }
}

#[test]
fn a_145_second_retime_of_many_aired_stories_pauses_briefly() {
    // 11/7 1800：改長度讓 9 則同時 −145 秒。門檻 2 分鐘時算異常，暫停幾輪。
    let mut g = Guard::default();
    let base: Vec<(String, i64)> = (0..9).map(|i| (format!("S{i}"), t("18:03:00") + i * 150)).collect();
    let r = |shift: i64, now: i64| -> Vec<RowObs> {
        base.iter().map(|(k, c)| RowObs { key: k.clone(), slug: k.clone(), cume: c + shift, aired: c + shift <= now }).collect()
    };
    g.step("1800", &r(0, t("18:48:00")), t("18:48:00"), &CFG);
    let s = g.step("1800", &r(-145, t("18:49:00")), t("18:49:00"), &CFG);
    assert!(s.anomaly.unwrap().contains("9 則已播出的稿"));
    assert!(s.new_suspects.is_empty(), "already aired stories never become suspects");
    for m in 50..=52 {
        let now = t(&format!("18:{m}:00"));
        let s = g.step("1800", &r(-145, now), now, &CFG);
        assert_eq!(s.cooling, m < 52);
    }
}

#[test]
fn switching_show_starts_over_but_keeps_suspects_for_the_sweep() {
    let mut g = Guard::default();
    warm(&mut g);
    g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    let s = g.step("1400", &rows(&[("X", "13:56:00")], "13:57:00"), t("13:57:00"), &CFG);
    assert!(s.anomaly.is_none() && !s.cooling);
    assert_eq!(s.holds.get("X"), Some(&Hold::Confirm));
    assert!(g.hold_suspect("1200", "M3", t("12:21:35"), CFG.threshold));
    g.new_day();
    assert!(!g.is_suspect("M3"));
}

#[test]
fn stable_rounds_of_one_writes_at_once() {
    let mut g = Guard::default();
    let cfg = GuardConfig { stable_rounds: 1, ..CFG };
    let s = g.step("1200", &rows(&normal(), "12:44:20"), t("12:44:20"), &cfg);
    assert!(s.holds.is_empty());
}

#[test]
fn suspect_keeps_suspect_status_across_key_change_without_triggering_cooldown() {
    let mut g = Guard::default();
    warm(&mut g);
    // 12:45:20 搬稿異常：M1～M3 標為可疑並進入冷卻（quiet = 0）。
    let s = g.step("1200", &rows(&moved(), "12:45:20"), t("12:45:20"), &CFG);
    assert_eq!(s.holds.get("M1"), Some(&Hold::Suspect));
    assert!(s.cooling);

    // 12:46:20（第 1 輪平靜）：M1 重存換 key 成 M1-v2，slug 仍是 M1。
    // 要沿用可疑狀態，且不能算新異常或重置冷卻計數。
    let mut r1 = rows(&moved(), "12:46:20");
    r1.iter_mut().find(|r| r.key == "M1").unwrap().key = "M1-v2".into();
    let s = g.step("1200", &r1, t("12:46:20"), &CFG);
    assert!(s.anomaly.is_none(), "換 key 不應重觸異常：{:?}", s.anomaly);
    assert!(s.new_suspects.is_empty(), "不應重複記為新可疑：{:?}", s.new_suspects);
    assert_eq!(s.holds.get("M1-v2"), Some(&Hold::Suspect));
    assert!(s.cooling);

    // 12:47:20（第 2 輪）、12:48:20（第 3 輪）：若 12:46:20 沒被重置，第 3 輪就應解除冷卻。
    let mut r2 = rows(&moved(), "12:47:20");
    r2.iter_mut().find(|r| r.key == "M1").unwrap().key = "M1-v2".into();
    assert!(g.step("1200", &r2, t("12:47:20"), &CFG).cooling);

    let mut r3 = rows(&moved(), "12:48:20");
    r3.iter_mut().find(|r| r.key == "M1").unwrap().key = "M1-v2".into();
    let s = g.step("1200", &r3, t("12:48:20"), &CFG);
    assert!(!s.cooling, "12:46:20 換 key 不得延長冷卻");
    assert_eq!(s.holds.get("M1-v2"), Some(&Hold::Suspect));

    // 冷卻結束後 12:49:20：M1 再換 key 成 M1-v3，仍須保持可疑，且不啟動新冷卻。
    let mut r4 = rows(&moved(), "12:49:20");
    r4.iter_mut().find(|r| r.key == "M1").unwrap().key = "M1-v3".into();
    let s = g.step("1200", &r4, t("12:49:20"), &CFG);
    assert!(s.anomaly.is_none() && !s.cooling);
    assert_eq!(s.holds.get("M1-v3"), Some(&Hold::Suspect));

    // 12:53:00 製作人重設硬時間、M1-v3 真的播到（12:52:00）：解除可疑。
    let mut r5 = rows(&normal(), "12:53:00");
    r5.iter_mut().find(|r| r.key == "M1").unwrap().key = "M1-v3".into();
    let s = g.step("1200", &r5, t("12:53:00"), &CFG);
    assert!(!g.is_suspect("M1-v3"));
    assert_ne!(s.holds.get("M1-v3"), Some(&Hold::Suspect));
}

#[test]
fn zero_length_structure_row_like_cm3_stays_exempt_but_real_story_triggers_suspect() {
    let row = |k: &str, slug: &str, c: &str, aired: bool| RowObs {
        key: k.into(),
        slug: slug.into(),
        cume: t(c),
        aired,
    };
    let (before, _) = swap_rounds();

    // 0:00 的 =====CM3===== 結構列維持豁免，不觸發異常與可疑。
    let mut with_cm = before.clone();
    with_cm.insert(3, row("CM-ins", "=====CM3=====", "15:09:52", true));
    let mut g = Guard::default();
    g.step("1500", &before, t("15:21:31"), &CFG);
    g.step("1500", &before, t("15:22:31"), &CFG);
    let s = g.step("1500", &with_cm, t("15:23:32"), &CFG);
    assert!(s.anomaly.is_none(), "{:?}", s.anomaly);
    assert!(!s.cooling && s.new_suspects.is_empty());

    // 0:00 的實體新聞稿（如 LIVE／直進／氣象／SOT）插進已播出範圍前，必須觸發異常並標可疑。
    let mut with_story = before.clone();
    with_story.insert(3, row("LIVE-ins", "合成直進1500", "15:09:52", true));
    let mut g2 = Guard::default();
    g2.step("1500", &before, t("15:21:31"), &CFG);
    g2.step("1500", &before, t("15:22:31"), &CFG);
    let s = g2.step("1500", &with_story, t("15:23:32"), &CFG);
    assert!(s.anomaly.is_some());
    assert!(s.cooling);
    assert_eq!(s.holds.get("LIVE-ins"), Some(&Hold::Suspect));
}
