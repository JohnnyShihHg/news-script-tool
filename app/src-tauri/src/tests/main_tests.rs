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
    fn room_switch_prepare_script_releases_beforeunload_and_updates_storage() {
        let custom = crate::collab_scripts::build_room_switch_prepare_script("roomB");
        assert!(custom.contains("__collabGuardAllowUnload"), "{custom}");
        assert!(custom.contains("window.onbeforeunload = null"), "{custom}");
        assert!(custom.contains("localStorage.setItem('collabWordRoom', \"roomB\")"), "{custom}");
        assert!(custom.contains("receive_scraped_text"), "{custom}");

        let def = crate::collab_scripts::build_room_switch_prepare_script("");
        assert!(def.contains("__collabGuardAllowUnload"), "{def}");
        assert!(def.contains("localStorage.removeItem('collabWordRoom')"), "{def}");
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
    use crate::collab_bridge::{
        append_error_for_frontend, compare_error_for_frontend,
        pre_write_scrape_error_for_frontend, COLLAB_EVAL_TIMEOUT,
    };

    #[test]
    fn a_write_reply_timeout_is_not_a_failure_that_stops_auto_refresh() {
        // 逾時 → [未就緒]：前端 isCollabNotReady 會把稿留著、不停自動刷新。
        let msg = append_error_for_frontend(COLLAB_EVAL_TIMEOUT);
        assert!(msg.starts_with("[未就緒]"), "{msg}");
        // 其他錯誤（例如沒有 Quill）照舊原樣回傳，前端照舊停掉自動刷新。
        assert_eq!(append_error_for_frontend("找不到編輯器"), "找不到編輯器");
    }

    #[test]
    fn compare_timeout_is_tagged_for_retry_while_window_closed_stays_fatal() {
        let msg = compare_error_for_frontend(COLLAB_EVAL_TIMEOUT);
        assert!(msg.starts_with("[比對逾時]"), "{msg}");
        assert!(msg.contains("10 秒"), "{msg}");
        let not_open = "還沒開啟協作工具視窗，請先點「開啟協作工具」。";
        assert_eq!(compare_error_for_frontend(not_open), not_open);
    }

    #[test]
    fn pre_write_scrape_timeout_retries_without_claiming_maybe_written() {
        let msg = pre_write_scrape_error_for_frontend(COLLAB_EVAL_TIMEOUT);
        assert!(msg.starts_with("[比對逾時]"), "{msg}");
        assert!(msg.contains("尚未送出寫入"), "{msg}");
        assert!(!msg.contains("可能已經寫進文件"), "{msg}");
        let not_open = "還沒開啟協作工具視窗，請先點「開啟協作工具」。";
        assert_eq!(pre_write_scrape_error_for_frontend(not_open), not_open);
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
    use crate::collab_scripts::{build_append_script, build_correct_script, SCRAPE_SCRIPT};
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
        let doc_embed_before = DOC.replace(
            "合成掃街0800 SOT 08:05:52 社會",
            "\u{fffc}合成掃街0800 SOT 08:05:52 社會",
        );
        let doc_embed_after = DOC.replace(
            "合成掃街0800 SOT 08:05:52 社會",
            "合成掃街0800 SOT 08:05:52 社會\u{fffc}",
        );
        let fixed_doc_embed_after = DOC.replace(
            "合成掃街0800 SOT 08:05:52 社會",
            "合成掃街0800 SOT 08:01:51 社會\u{fffc}",
        );
        let doc_end_heading = format!("{DOC}\n\n==== 09 ====");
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
            // --- P1-1：末尾標題行格式保護 ---
            json!({
                "name": "P1-1 append：文件末尾是標題行且換行繼承標題時，新內文與空行不繼承標題",
                "doc": doc_end_heading,
                "headers": ["==== 09 ===="],
                "inheritHeader": true,
                "script": build_append_script(write),
                "expectDoc": format!("{doc_end_heading}\n\n{write}"),
                "expectHeaders": ["==== 09 ====", "==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "P1-1 append：文件末尾是標題行且換行不繼承時，維持原有與新標題正確",
                "doc": doc_end_heading,
                "headers": ["==== 09 ===="],
                "inheritHeader": false,
                "script": build_append_script(write),
                "expectDoc": format!("{doc_end_heading}\n\n{write}"),
                "expectHeaders": ["==== 09 ====", "==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 1,
            }),
            // --- P1-2：改寫前核對實際位置文字 ---
            json!({
                "name": "P1-2 correct：時間前方含非文字 embed 元素時略過、不動文件",
                "doc": doc_embed_before,
                "script": build_correct_script(&plan.corrections),
                "expectDoc": doc_embed_before,
                "expectHeaders": [],
                "expectReply": { "Ok": "[{\"ok\":false,\"reason\":\"時間前方含非文字元素，無法精準定位\"}]" },
                "expectPagehide": 1,
            }),
            json!({
                "name": "P1-2 correct：時間後方含非文字 embed 元素時仍正常校正且保留 embed",
                "doc": doc_embed_after,
                "script": build_correct_script(&plan.corrections),
                "expectDoc": fixed_doc_embed_after,
                "expectHeaders": [],
                "expectReply": { "Ok": "[{\"ok\":true}]" },
                "expectPagehide": 1,
            }),
            // --- P1-3：SCRAPE_SCRIPT 排除側欄大綱 ---
            json!({
                "name": "P1-3 scrape：側欄大綱含「連線中斷1800」「離線示威1800」不誤報未就緒",
                "doc": DOC,
                "isScrape": true,
                "html": "<header><span id=\"statusText\">已同步</span></header><aside class=\"outline-panel\"><div class=\"outline-list\"><div class=\"outline-item\"><span class=\"outline-item-label\">連線中斷1800 SOT 18:05:00</span><span class=\"outline-item-label\">離線示威1800 SOT 18:10:00</span><span class=\"outline-item-label\">正在載入共同文章1800</span></div></div></aside>",
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Ok": format!("{DOC}\n") },
                "expectPagehide": 0,
            }),
            json!({
                "name": "P1-3 scrape：狀態區顯示「正在載入共同文章」仍回 [未就緒]",
                "doc": DOC,
                "isScrape": true,
                "html": "<main><p>正在載入共同文章…</p></main>",
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "[未就緒] 協作工具顯示「正在載入共同文章…」，文件還沒讀完或沒連上，這一輪先不比對、不寫入。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "P1-3 scrape：狀態區顯示「連線中」仍回 [未就緒]",
                "doc": DOC,
                "isScrape": true,
                "html": "<aside class=\"outline-panel\"><div class=\"outline-list\"><span class=\"outline-item-label\">一般標題</span></div></aside><header><span id=\"statusText\">連線中…</span></header>",
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "[未就緒] 協作工具顯示「連線中…」，文件還沒讀完或沒連上，這一輪先不比對、不寫入。" },
                "expectPagehide": 0,
            }),
            // --- 單機第 1 點：開頁後中途接收停擺／背景補讀中擋住 SCRAPE_SCRIPT 與 nudgePush ---
            json!({
                "name": "scrape：開頁後中途接收停擺（receiveStalled）即使狀態顯示已同步也回 [未就緒]",
                "doc": DOC,
                "isScrape": true,
                "html": "<header><span id=\"statusText\">已同步</span></header>",
                "guard": {
                    "coldBackfillDone": true,
                    "receiveStalled": true,
                    "staleReason": "伺服器那段（101～150）沒拿到",
                    "backfillInFlight": false
                },
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "[未就緒] 守門員偵測到協作頁收不到別人的更新（伺服器那段（101～150）沒拿到），這一輪先不比對、不寫入。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "scrape：開頁後中途背景補讀中（backfillInFlight）即使狀態顯示已同步也回 [未就緒]",
                "doc": DOC,
                "isScrape": true,
                "html": "<header><span id=\"statusText\">已同步</span></header>",
                "guard": {
                    "coldBackfillDone": true,
                    "receiveStalled": false,
                    "backfillInFlight": true
                },
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Err": "[未就緒] 守門員正在背景補讀整份協作文件，這一輪先不比對、不寫入。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "scrape：接收停擺與補讀都解除後恢復正常讀取",
                "doc": DOC,
                "isScrape": true,
                "html": "<header><span id=\"statusText\">已同步</span></header>",
                "guard": {
                    "coldBackfillDone": true,
                    "receiveStalled": false,
                    "backfillInFlight": false,
                    "canPushResult": true
                },
                "script": SCRAPE_SCRIPT,
                "expectDoc": DOC,
                "expectHeaders": [],
                "expectReply": { "Ok": format!("{DOC}\n") },
                "expectPagehide": 0,
            }),
            json!({
                "name": "append：守門員處於接收停擺或 canPush=false 時，不派發 pagehide 硬推",
                "doc": DOC,
                "guard": {
                    "coldBackfillDone": true,
                    "receiveStalled": true,
                    "backfillInFlight": false,
                    "canPushResult": false
                },
                "script": build_append_script(write),
                "expectDoc": format!("{DOC}\n\n{write}"),
                "expectHeaders": ["==== 08 ====", "合成颱風0900 SOT 09:01:00 生活"],
                "expectReply": { "Ok": "已寫入 6 行到文件最下方（其中 2 行設為標題）。" },
                "expectPagehide": 0,
            }),
            json!({
                "name": "correct：守門員處於背景補讀中（backfillInFlight）時，不派發 pagehide 硬推",
                "doc": DOC,
                "headers": ["合成掃街0800 SOT 08:05:52 社會"],
                "guard": {
                    "coldBackfillDone": true,
                    "receiveStalled": false,
                    "backfillInFlight": true,
                    "canPushResult": false
                },
                "script": build_correct_script(&plan.corrections),
                "expectDoc": fixed_doc,
                "expectHeaders": ["合成掃街0800 SOT 08:01:51 社會"],
                "expectReply": { "Ok": "[{\"ok\":true}]" },
                "expectPagehide": 0,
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
    use crate::window_ops::{
        auto_window_size, initial_window_size, parse_window_preset, secondary_windows_to_close,
    };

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
    fn closing_main_window_closes_collab_but_closing_collab_keeps_main() {
        assert_eq!(
            secondary_windows_to_close("main", ["main", "collab"]),
            vec!["collab"]
        );
        assert_eq!(
            secondary_windows_to_close("main", ["main", "collab", "preview"]),
            vec!["collab", "preview"]
        );
        assert!(secondary_windows_to_close("main", ["main"]).is_empty());
        assert!(secondary_windows_to_close("collab", ["main", "collab"]).is_empty());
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

mod collab_write_events_tests {
    use crate::aired_events::{append_aired_events_at, AiredEventSource};
    use crate::collab_doc::{
        build_aired_events_from_parts, reconstruct_actual_log_note, CheckedAppendDto,
        WriteEventMeta,
    };
    use chrono::NaiveDate;
    use news_script_core::doc_match::{filter_write_parts_with_prelist, WritePart};

    fn story(slug: &str) -> WritePart {
        WritePart {
            slug: Some(slug.to_string()),
            text: format!("{slug} SOT 18:00:00\n合成標題\n\n合成內文\n#合成"),
        }
    }

    fn divider(text: &str) -> WritePart {
        WritePart { slug: None, text: text.to_string() }
    }

    fn meta(show: &str, aired: &str, refresh: bool) -> WriteEventMeta {
        WriteEventMeta {
            show: show.to_string(),
            aired: aired.to_string(),
            refresh,
        }
    }

    #[test]
    fn partial_drop_separates_dropped_in_doc_from_local_and_ignores_dividers() {
        let parts = vec![
            divider("==== 18 ===="),
            story("合成甲1800"),
            story("合成乙1800"),
            divider("==== 19 ===="),
        ];
        let metas = vec![
            meta("", "", false),
            meta("1800", "18:05:10", false),
            meta("1800", "9:08:00", true),
            meta("", "", false),
        ];
        let doc = "==========1219==========\n==== 18 ====\n合成甲1800 SOT 18:05:10\n";
        let filtered = filter_write_parts_with_prelist(
            &parts,
            Some("==========1219=========="),
            &[],
            doc,
            "1219",
            "1218",
            &["抓新".to_string()],
        );
        assert_eq!(filtered.dropped, vec!["==== 18 ====", "合成甲1800"]);
        assert_eq!(filtered.dropped_slugs, vec!["合成甲1800"]);
        assert_eq!(filtered.dropped_indices, vec![1]);

        let dropped_events = build_aired_events_from_parts(
            &parts,
            Some(&metas),
            &filtered.dropped_indices,
            false,
            true,
        );
        assert_eq!(dropped_events.len(), 1);
        assert_eq!(dropped_events[0].slug, "合成甲1800");
        assert_eq!(dropped_events[0].show, "1800");
        assert_eq!(dropped_events[0].source, AiredEventSource::DroppedInDoc);
        assert!(!dropped_events[0].refresh);

        let local_events = build_aired_events_from_parts(
            &parts,
            Some(&metas),
            &filtered.dropped_indices,
            false,
            false,
        );
        assert_eq!(local_events.len(), 1);
        assert_eq!(local_events[0].slug, "合成乙1800");
        assert_eq!(local_events[0].show, "1800");
        assert_eq!(local_events[0].aired, "9:08:00");
        assert_eq!(local_events[0].source, AiredEventSource::Local);
        assert!(local_events[0].refresh);

        let note = reconstruct_actual_log_note(
            &parts,
            Some(&metas),
            &filtered.dropped_indices,
            Some("==========1219=========="),
            doc,
            ("1219", "1218"),
            false,
        );
        assert_eq!(
            note,
            "1 則（合成乙1800）｜分隔線 ==== 19 ====｜播出 9:08:00｜抓新 合成乙1800"
        );
    }

    #[test]
    fn reconstruct_log_note_rejects_out_of_bounds_aired_time() {
        let parts = vec![story("合成甲1800"), story("合成乙1800"), story("合成丙1800")];
        let metas = vec![
            meta("1800", "18:00:00", false),
            meta("1800", "12:60:00", false),
            meta("1800", "9:05:00", false),
        ];
        let doc = "==========1219==========\n合成甲1800 SOT 18:00:00\n";
        let note = reconstruct_actual_log_note(
            &parts,
            Some(&metas),
            &[0],
            None,
            doc,
            ("1219", "1218"),
            false,
        );
        assert_eq!(note, "2 則（合成乙1800、合成丙1800）｜播出 -、9:05:00");

        let only_invalid = reconstruct_actual_log_note(
            &parts[..2],
            Some(&metas[..2]),
            &[0],
            None,
            doc,
            ("1219", "1218"),
            false,
        );
        assert_eq!(only_invalid, "1 則（合成乙1800）");
    }

    #[test]
    fn reconstruct_log_note_handles_only_divider_kept_manual_header_and_missing_metas() {
        let parts = vec![story("合成甲1800"), divider("==== 19 ====")];
        let doc = "==========1218==========\n合成甲1800 SOT 18:05:10\n";
        let note = reconstruct_actual_log_note(
            &parts,
            None,
            &[0],
            Some("==========1219=========="),
            doc,
            ("1219", "1218"),
            true,
        );
        assert_eq!(
            note,
            "手動寫入 0 則｜分隔線 ==== 19 ====｜日期分隔線 ==========1219=========="
        );
    }

    #[test]
    fn checked_append_dto_serializes_timed_out_and_dropped_slugs() {
        let dto = CheckedAppendDto {
            message: None,
            timed_out: true,
            dropped: vec!["==== 18 ====".to_string(), "合成甲1800".to_string()],
            dropped_slugs: vec!["合成甲1800".to_string()],
        };
        let v = serde_json::to_value(&dto).unwrap();
        assert_eq!(v["message"], serde_json::Value::Null);
        assert_eq!(v["timed_out"], true);
        assert_eq!(v["dropped"], serde_json::json!(["==== 18 ====", "合成甲1800"]));
        assert_eq!(v["dropped_slugs"], serde_json::json!(["合成甲1800"]));
    }

    #[test]
    fn midnight_2400_write_and_bad_dir_do_not_panic() {
        let dir = std::env::temp_dir().join(format!(
            "nst-main-aired-events-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let parts = vec![story("合成跨夜2400"), story("合成已寫2400")];
        let metas = vec![meta("2400", "24:05:00", false), meta("2400", "24:02:00", false)];
        let dropped_events = build_aired_events_from_parts(&parts, Some(&metas), &[1], false, true);
        let local_events = build_aired_events_from_parts(&parts, Some(&metas), &[1], false, false);

        let now = NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(0, 10, 0)
            .unwrap();
        assert_eq!(append_aired_events_at(&dir, now, "02:00", &dropped_events).unwrap(), 1);
        assert_eq!(append_aired_events_at(&dir, now, "02:00", &local_events).unwrap(), 1);

        let raw = std::fs::read_to_string(dir.join("20261219.jsonl")).unwrap();
        let lines: Vec<serde_json::Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["source"], "dropped_in_doc");
        assert_eq!(lines[0]["aired"], "24:02:00");
        assert_eq!(lines[1]["source"], "local");
        assert_eq!(lines[1]["aired"], "24:05:00");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

mod config_security_tests {
    use crate::storage::validate_config;
    use news_script_core::config::Config;

    #[test]
    fn save_config_validation_rejects_ftp_control_chars_and_invalid_gemini_model() {
        let base = Config::default();
        assert!(validate_config(&base).is_ok());

        for bad in ["192.0.2.1\r\nUSER x", "host\n", "host\0"] {
            let mut cfg = base.clone();
            cfg.inews.server = bad.into();
            assert!(validate_config(&cfg).is_err(), "server 含控制字元應被拒：{bad:?}");

            let mut cfg = base.clone();
            cfg.inews.queue = bad.into();
            assert!(validate_config(&cfg).is_err(), "queue 含控制字元應被拒：{bad:?}");
        }

        for bad_model in ["", "gemini-2.5/evil", "gemini?x=1", "gemini\n2.5", "a..b"] {
            let mut cfg = base.clone();
            cfg.gemini.model = bad_model.into();
            assert!(validate_config(&cfg).is_err(), "非法 gemini.model 應被拒：{bad_model:?}");
        }
    }

    #[test]
    fn import_config_template_does_not_write_before_frontend_confirm() {
        let src = include_str!("../storage.rs").replace("\r\n", "\n");
        let start = src.find("pub async fn import_config_template(").expect("找不到 import_config_template");
        let end = src[start..].find("\n}\n").map(|i| start + i).expect("找不到函式結尾");
        let body: String = src[start..end]
            .lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["save_config_inner(", "save_to_path(", "atomic_write(", "fs::write("] {
            assert!(!body.contains(forbidden), "import_config_template 不可在前端確認前寫入設定：{forbidden}");
        }
    }
}

mod gemini_batch_tests {
    use crate::import_cmds::run_transport_guarded_items;

    #[tokio::test]
    async fn transport_errors_abort_remaining_items_after_two_in_a_row_and_reset_on_other_results() {
        // 1) 連續兩筆連線錯誤即短路：第 3、4 筆不再實際呼叫 run_one
        let mut called = Vec::new();
        let res = run_transport_guarded_items(
            vec!["a", "b", "c", "d"],
            2,
            |_, _, _| {},
            |item| {
                called.push(item);
                Box::pin(async move {
                    (
                        true,
                        format!("{item} timeout"),
                        Err::<String, String>(format!("{item} timeout")),
                    )
                })
            },
            |_, skip_msg| Err::<String, String>(skip_msg),
        )
        .await;
        assert_eq!(called, vec!["a", "b"]);
        assert_eq!(res.len(), 4);
        assert!(res[2].as_ref().unwrap_err().contains("連線連續失敗"));
        assert!(res[3].as_ref().unwrap_err().contains("連線連續失敗"));

        // 2) 中間穿插成功或非連線錯誤（如 429）時會重置連續計數
        let mut called2 = Vec::new();
        let res2 = run_transport_guarded_items(
            vec!["t1", "ok", "t2", "429", "t3"],
            2,
            |_, _, _| {},
            |item| {
                called2.push(item);
                Box::pin(async move {
                    match item {
                        "ok" => (false, String::new(), Ok("ok".to_string())),
                        "429" => (false, "429".into(), Err("429".to_string())),
                        _ => (true, format!("{item} net"), Err(format!("{item} net"))),
                    }
                })
            },
            |_, skip_msg| Err(skip_msg),
        )
        .await;
        assert_eq!(called2, vec!["t1", "ok", "t2", "429", "t3"]);
        assert!(res2[1].is_ok());
    }
}
