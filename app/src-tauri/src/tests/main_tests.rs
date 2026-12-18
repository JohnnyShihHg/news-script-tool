mod bulk_tests {
    use crate::collab_doc::{bulk_step, BulkWatch};
    use std::time::{Duration, Instant};

    #[test]
    fn a_big_paste_or_delete_holds_for_a_minute_but_the_tools_own_writes_do_not() {
        let t0 = Instant::now();
        let mut w = BulkWatch::default();
        assert_eq!(bulk_step(&mut w, "1115", 629, 20, 60, t0).0, None, "第一次只記下來");
        // 工具自己寫了 7 行：不算。
        w.own = 7;
        assert_eq!(bulk_step(&mut w, "1115", 636, 20, 60, t0).0, None);
        // 有人一次貼上 90 行（11/15 16:42 的樣子）：暫停 60 秒。
        let (left, log) = bulk_step(&mut w, "1115", 726, 20, 60, t0);
        assert_eq!(left, Some(60));
        assert!(log.unwrap().contains("+90"));
        // 30 秒後還在等；這段時間文件沒再大動，60 秒到了就恢復。
        assert_eq!(bulk_step(&mut w, "1115", 726, 20, 60, t0 + Duration::from_secs(30)).0, Some(30));
        assert_eq!(bulk_step(&mut w, "1115", 727, 20, 60, t0 + Duration::from_secs(61)).0, None);
        // 刪掉 47 行也算；等待中又大動就重新計時。
        assert_eq!(bulk_step(&mut w, "1115", 680, 20, 60, t0 + Duration::from_secs(70)).0, Some(60));
        // 同事一般打一則稿（幾行）不算。
        let mut w = BulkWatch::default();
        bulk_step(&mut w, "1115", 700, 20, 60, t0);
        assert_eq!(bulk_step(&mut w, "1115", 706, 20, 60, t0).0, None);
        // 換日重新開始，不跟前一天比。
        assert_eq!(bulk_step(&mut w, "1116", 5, 20, 60, t0).0, None);
    }
}

mod idle_reply_tests {
    use crate::collab_bridge::{
        auto_reload_log_line, build_collab_url, collab_url_room, normalize_collab_room,
        split_idle_reply, validate_collab_url, CollabIdle, COLLAB_URL, DEFAULT_COLLAB_ROOM,
    };

    #[test]
    fn the_idle_reply_carries_the_guard_auto_reload_report() {
        assert_eq!(split_idle_reply("42"), (CollabIdle { idle: Some(42), ..Default::default() }, None));
        let (secs, report) = split_idle_reply(r#"5|{"at":"2026-11-20T09:10:00.000Z","status":"待同步 3 筆","seconds":61,"lastPushAgo":75}"#);
        assert_eq!(secs.idle, Some(5));
        let line = auto_reload_log_line(&report.unwrap());
        assert!(line.starts_with("[重整] 協作視窗卡在「待同步 3 筆」61 秒"), "{line}");
        assert!(line.contains("上次推送 75 秒前"), "{line}");
        // 壞掉的 JSON 也要記一行，不能讓紀錄消失。
        assert!(auto_reload_log_line("not json").starts_with("[重整]"));
    }

    #[test]
    fn idle_reply_and_collab_url_handle_room_names() {
        let (st, _) = split_idle_reply("12,1000,2000,helper4-20261217");
        assert_eq!(st.idle, Some(12));
        assert_eq!(st.synced_at, Some(1000));
        assert_eq!(st.pushed_at, Some(2000));
        assert_eq!(st.room.as_deref(), Some("helper4-20261217"));

        assert_eq!(normalize_collab_room(" helper4 2026/12/17 "), "helper4-20261217");
        let u_def = build_collab_url("", "").unwrap();
        assert_eq!(u_def.as_str(), format!("{COLLAB_URL}?room={DEFAULT_COLLAB_ROOM}"));
        assert_eq!(collab_url_room(&u_def), "");
        assert_eq!(build_collab_url("", DEFAULT_COLLAB_ROOM).unwrap().as_str(), u_def.as_str());
        let u = build_collab_url("", "helper4-20261217").unwrap();
        assert_eq!(collab_url_room(&u), "helper4-20261217");

        // 自訂協作網址：留空房間時不強加舊預設房；填房間時覆寫 room 參數；非法協定拒絕
        assert!(validate_collab_url("").is_ok());
        assert!(validate_collab_url("https://collab.example.com/helper4").is_ok());
        assert!(validate_collab_url("http://10.0.0.8:3000/doc").is_ok());
        assert!(validate_collab_url("javascript:alert(1)").is_err());
        assert!(validate_collab_url("not-a-url").is_err());
        let custom_plain = build_collab_url("https://collab.example.com/doc", "").unwrap();
        assert_eq!(custom_plain.as_str(), "https://collab.example.com/doc");
        let custom_room = build_collab_url("https://collab.example.com/doc?foo=1&room=old", "room-new").unwrap();
        assert_eq!(custom_room.as_str(), "https://collab.example.com/doc?foo=1&room=room-new");
        let custom_keep = build_collab_url("https://collab.example.com/doc?room=keep-me", "").unwrap();
        assert_eq!(custom_keep.as_str(), "https://collab.example.com/doc?room=keep-me");
    }

    #[test]
    fn the_idle_reply_carries_the_guard_sync_times() {
        // 守門員 1.6.0：秒數後面接「已同步時間,推送時間」，可能再接自動重整紀錄。
        let (idle, report) = split_idle_reply("7,1795000001000,1795000000500");
        assert_eq!(idle, CollabIdle { idle: Some(7), synced_at: Some(1795000001000), pushed_at: Some(1795000000500), room: None });
        assert_eq!(report, None);
        let (idle, report) = split_idle_reply(r#"3,1795000001000,0|{"status":"待同步 1 筆"}"#);
        assert_eq!(idle, CollabIdle { idle: Some(3), synced_at: Some(1795000001000), pushed_at: None, room: None });
        assert!(report.unwrap().contains("待同步"));
    }
}

mod append_error_tests {
    use crate::collab_bridge::{append_error_for_frontend, COLLAB_EVAL_TIMEOUT};

    #[test]
    fn a_write_reply_timeout_is_not_a_failure_that_stops_auto_refresh() {
        // 逾時 → [未就緒]：前端 isCollabNotReady 會把稿留著、不停自動刷新。
        let msg = append_error_for_frontend(COLLAB_EVAL_TIMEOUT);
        assert!(msg.starts_with("[未就緒]"), "{msg}");
        // 其他錯誤（例如沒有 Quill）照舊原樣回傳，前端照舊停掉自動刷新。
        assert_eq!(append_error_for_frontend("找不到編輯器"), "找不到編輯器");
    }
}

mod lock_tests {
    use crate::lock_or_recover;
    use std::sync::{Arc, Mutex};

    /// 回歸：毒化之後還是要能拿到鎖。
    ///
    /// 舊寫法 `lock().unwrap()` 在這裡會 panic，而且是每一次都 panic —— 設定、匯入、
    /// 產生關鍵字全部跟著死，App 等於變磚只能重開。
    #[test]
    fn a_poisoned_lock_still_hands_back_its_value() {
        let m = Arc::new(Mutex::new(String::from("設定還在")));

        // 製造毒化：另一條執行緒持鎖時 panic。
        let m2 = Arc::clone(&m);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let _ = std::thread::spawn(move || {
            let _guard = m2.lock().unwrap();
            panic!("模擬持鎖時出事");
        })
        .join();
        std::panic::set_hook(previous);

        assert!(m.lock().is_err(), "這把鎖現在應該是毒化狀態");
        assert_eq!(*lock_or_recover(&m), "設定還在");
        // 毒化不會自己消失，所以第二次也要能拿到。
        assert_eq!(*lock_or_recover(&m), "設定還在");
    }
}

/// 寫入、時間校正注入腳本的 golden test（AUDIT_REPORT #1、#10）。
///
/// 腳本要在協作頁面裡跑才看得出對錯，所以這裡只負責「固定的輸入 → 產生腳本＋預期結果」，
/// 寫到 `app/tests/generated/collab-cases.js`；`app/tests/fake-quill.html` 用假的 Quill
/// 跑每一個腳本，比對文件文字、標題行、回覆。完全不碰真的協作文件。
/// `check.ps1` 先跑 cargo test（產生檔案）再開那一頁。
mod collab_script_cases {
    use crate::collab_scripts::{build_append_script, build_correct_script};
    use news_script_core::doc_match::{plan_time_corrections, TimeRow};
    use serde_json::{json, Value};

    const DOC: &str = "==========1119==========\n合成昨天0800 SOT 08:05:52\n==========1120==========\n合成掃街0800 SOT 08:05:52 社會\n合成掃街標題\n內文";

    fn row(slug: &str, time: &str) -> TimeRow {
        TimeRow {
            show: "0800".into(),
            slug: slug.into(),
            time: time.into(),
            nominal: 8 * 3600,
            start: 7 * 3600 + 30 * 60,
            end: 8 * 3600 + 55 * 60,
        }
    }

    fn cases() -> Vec<Value> {
        let write = "==== 08 ====\n\n合成颱風0900 SOT 09:01:00 生活\n合成颱風標題\n合成內文\n#颱風";
        let special = "合成引號0900 SOT 09:02:00\n\"雙引號\" '單引號' `反引號` ${x} \\反斜線 </script> \u{2028}行分隔";
        let plan = plan_time_corrections(DOC, "1120", &[row("合成掃街0800", "08:01:51")], &["抓新".to_string()], 10);
        assert_eq!(plan.corrections.len(), 1, "樣本文件要剛好有一行要校正");
        let fixed_doc = DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:01:51 社會");
        vec![
            json!({
                "name": "append：文件最下方空一行接上，時間行和分隔線設成標題",
                "doc": DOC,
                "script": build_append_script(write),
                "expectDoc": format!("{DOC}\n\n{write}"),
                "expectHeaders": ["==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：空文件不加前導空行",
                "doc": "",
                "script": build_append_script("合成第一則0600 SOT 06:01:00"),
                "expectDoc": "合成第一則0600 SOT 06:01:00",
                "expectHeaders": ["合成第一則0600 SOT 06:01:00"],
                "expectReply": { "Ok": "已寫入 1 行到文件最下方（其中 1 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：引號、反斜線、</script>、行分隔字元原樣寫入",
                "doc": DOC,
                "script": build_append_script(special),
                "expectDoc": format!("{DOC}\n\n{special}"),
                "expectHeaders": ["合成引號0900 SOT 09:02:00"],
                "expectReply": { "Ok": "已寫入 2 行到文件最下方（其中 1 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                // #10：腳本是同步寫完才回覆的。回覆送不回來（App 端 10 秒逾時）時文件其實已經寫進去，
                // 所以「逾時」不能當成「沒寫」——後端改回 [未就緒]（append_error_for_frontend），
                // 前端把稿留著、不停自動刷新，下一輪重新比對文件確認。
                "name": "append：回覆一直沒送回（逾時）時，文件已經寫進去了",
                "doc": DOC,
                "script": build_append_script(write),
                "replyHangs": true,
                "expectDoc": format!("{DOC}\n\n{write}"),
                "expectHeaders": ["==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "append：頁面沒有 Quill 時回錯誤、不動文件",
                "doc": DOC,
                "script": build_append_script(write),
                "noQuill": true,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "協作工具頁面上找不到 Quill，無法寫入。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "correct：只換時間字串，行的標題格式保留",
                "doc": DOC,
                "headers": ["合成掃街0800 SOT 08:05:52 社會"],
                "script": build_correct_script(&plan.corrections),
                "expectDoc": fixed_doc,
                "expectHeaders": ["合成掃街0800 SOT 08:01:51 社會"],
                "expectReply": { "Ok": "[{\"ok\":true}]" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "correct：讀文件之後那一行被改過，就放棄、不動文件",
                "doc": DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:05:52 社會(勿上網)"),
                "script": build_correct_script(&plan.corrections),
                "expectDoc": DOC.replace("合成掃街0800 SOT 08:05:52 社會", "合成掃街0800 SOT 08:05:52 社會(勿上網)"),
                "expectHeaders": [],
                "expectReply": { "Ok": "[{\"ok\":false,\"reason\":\"該行內容已變動：合成掃街0800 SOT 08:05:52 社會(勿上網)\"}]" },
                "expectPagehide": 1,
            }),
        ]
    }

    #[test]
    fn collab_script_cases_are_written_for_the_fake_quill_page() {
        let cases = cases();
        let body = format!(
            "// 自動產生：cargo test（main.rs collab_script_cases）。不要手改、不要 commit。\nwindow.__collabCases = {};\n",
            serde_json::to_string_pretty(&cases).unwrap()
        );
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("tests").join("generated");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collab-cases.js");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body.as_str()) {
            std::fs::write(&path, body).unwrap();
        }
    }
}

mod window_size_tests {
    use crate::collab_bridge::percent_decode;
    use crate::inews_cmds::parse_broadcast_day_start_secs;
    use crate::window_ops::{auto_window_size, initial_window_size, parse_window_preset};

    #[test]
    fn the_default_window_is_one_preset_smaller_than_the_screen() {
        assert_eq!(auto_window_size((1920, 1080)), Some((1280, 720)));
        assert_eq!(auto_window_size((2560, 1440)), Some((1920, 1080)));
        assert_eq!(auto_window_size((3840, 2160)), Some((2560, 1440)));
        // 1920×1200 之類的螢幕：寬高都要放得下。
        assert_eq!(auto_window_size((1920, 1200)), Some((1280, 720)));
        // 720 的螢幕沒有更小一級：最大化。
        assert_eq!(auto_window_size((1280, 720)), None);
    }

    #[test]
    fn a_remembered_size_wins_unless_it_no_longer_fits_the_screen() {
        assert_eq!(initial_window_size(Some((1500, 900)), (1920, 1080)), Some((1500, 900)));
        // 上次在 4K 螢幕拉大的，換到 1080 的螢幕就改回自動。
        assert_eq!(initial_window_size(Some((2560, 1440)), (1920, 1080)), Some((1280, 720)));
        assert_eq!(initial_window_size(None, (2560, 1440)), Some((1920, 1080)));
    }

    #[test]
    fn settings_presets_parse_and_reject_unknown_sizes() {
        assert_eq!(parse_window_preset("1920x1080", (3840, 2160)), Ok(Some((1920, 1080))));
        assert_eq!(parse_window_preset("auto", (1920, 1080)), Ok(Some((1280, 720))));
        assert!(parse_window_preset("1000x500", (1920, 1080)).is_err());
        assert!(parse_window_preset("big", (1920, 1080)).is_err());
    }

    #[test]
    fn percent_decode_handles_multibyte_utf8_after_percent_without_panic() {
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        assert_eq!(percent_decode("bad%中文tail"), "bad%中文tail");
        assert_eq!(percent_decode("ok%20%"), "ok %");
    }

    #[test]
    fn broadcast_day_start_shift_handles_midnight_rollover() {
        let bds = parse_broadcast_day_start_secs("02:00");
        assert_eq!(bds, 7200);
        let shift = |s: i64| if s < bds { s + 86_400 } else { s };
        // 凌晨 00:30 (1800s) 視為前一天播出日延續 (88200s)，應大於 18:30 (66600s) 與 19:30 (70200s)。
        assert!(shift(18 * 3600 + 30 * 60) <= shift(30 * 60));
        assert!(shift(19 * 3600 + 30 * 60) <= shift(30 * 60));
    }

    #[test]
    fn persist_collab_titles_writes_merges_and_prunes_old_files() {
        let dir = std::env::temp_dir().join(format!(
            "nst-collab-titles-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old_file = dir.join("20261101.json");
        std::fs::write(&old_file, "{}").unwrap();

        let doc = "\
==========1217==========
==== 24 ====
合成跨夜2400 SOT 00:15:00
合成跨夜標題內容

==========1218==========
==== 08 ====
00 合成氣象0822 LIVE 08:21:52
【合成氣象】最新》周末強冷空氣報到
";
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 18)
            .unwrap()
            .and_hms_opt(10, 0, 0)
            .unwrap();
        crate::collab_doc::persist_collab_titles(&dir, doc, "02:00", now, 2000).unwrap();
        assert!(!old_file.exists(), "超過 14 天的舊檔應被淘汰");
        let today_raw = std::fs::read_to_string(dir.join("20261218.json")).unwrap();
        assert!(today_raw.contains("【合成氣象】最新》周末強冷空氣報到"));
        assert!(today_raw.contains("\"changed_at\":2000"));
        assert!(dir.join("20261217.json").exists());

        // 空文件不覆蓋現有檔案
        crate::collab_doc::persist_collab_titles(&dir, "", "02:00", now, 2100).unwrap();
        let still_there = std::fs::read_to_string(dir.join("20261218.json")).unwrap();
        assert_eq!(still_there, today_raw);

        // 改標題後只更新 changed_at
        let doc2 = doc.replace("【合成氣象】最新》周末強冷空氣報到", "【合成氣象】強烈冷氣團報到");
        crate::collab_doc::persist_collab_titles(&dir, &doc2, "02:00", now, 2200).unwrap();
        let updated = std::fs::read_to_string(dir.join("20261218.json")).unwrap();
        assert!(updated.contains("【合成氣象】強烈冷氣團報到"));
        assert!(updated.contains("\"changed_at\":2200"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
