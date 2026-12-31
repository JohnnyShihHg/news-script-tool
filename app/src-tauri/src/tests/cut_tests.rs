use super::*;

fn temp_root(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("nst-cut-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn old_cutter_without_check_says_to_clear_the_setting() {
    let argparse = "剪輯程式沒有回結果：usage: news_cut [-h] {run,days,watch} ... / news_cut: error: \
                    argument cmd: invalid choice: 'check' (choose from 'run', 'days', 'watch')";
    let hint = old_cutter_hint(argparse, r"D:\old-cut");
    assert!(hint.contains("舊版") && hint.contains(r"D:\old-cut") && hint.contains("清空"), "{hint}");
    assert_eq!(old_cutter_hint("ffmpeg 找不到", "x"), "ffmpeg 找不到");
}

#[test]
fn day_must_be_eight_digits() {
    assert!(valid_day("20991231").is_ok());
    for bad in ["2099123", "..\\x1234", "2099-12-31", ""] {
        assert!(valid_day(bad).is_err(), "{bad}");
    }
}

#[test]
fn slug_becomes_a_safe_file_name() {
    assert_eq!(safe_file_stem("測試／新聞A"), "測試／新聞A");
    assert_eq!(
        safe_file_stem(r#"a/b\c:d*e?f"g<h>i|j"#),
        "a_b_c_d_e_f_g_h_i_j"
    );
    assert_eq!(safe_file_stem(" ..x.. "), "x");
    assert_eq!(safe_file_stem("..."), "_");
}

#[test]
fn review_round_trips_and_can_be_withdrawn() {
    let root = temp_root("review");
    save_review(
        &root,
        "20991231",
        "假新聞A",
        "對",
        None,
        "PC1",
        "2099-12-31T07:00:00",
    )
    .unwrap();
    save_review(
        &root,
        "20991231",
        "假:新聞B",
        "重剪",
        None,
        "PC1",
        "2099-12-31T07:01:00",
    )
    .unwrap();
    let day = load_day(&root, "20991231").unwrap();
    assert!(day["state"].is_null());
    assert_eq!(day["reviews"]["假新聞A"]["verdict"], "對");
    assert_eq!(day["reviews"]["假:新聞B"]["verdict"], "重剪");
    save_review(&root, "20991231", "假新聞A", "", None, "PC1", "x").unwrap();
    save_review(&root, "20991231", "沒確認過", "", None, "PC1", "x").unwrap();
    let day = load_day(&root, "20991231").unwrap();
    assert!(day["reviews"].get("假新聞A").is_none());
    assert!(save_review(&root, "20991231", "x", "亂寫", None, "PC1", "x").is_err());
    assert!(save_review(&root, "20991231", "x", "對", Some("bad"), "PC1", "x").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn missing_root_is_an_error_not_an_empty_day() {
    let root = std::env::temp_dir().join("nst-cut-test-no-such-root");
    assert!(load_day(&root, "20991231").unwrap_err().contains("找不到"));
}

#[test]
fn state_file_with_bom_is_read() {
    let root = temp_root("state");
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::write(
        root.join("state").join("20991231.json"),
        "\u{feff}{\"假\":{\"slug\":\"假\"}}",
    )
    .unwrap();
    let day = load_day(&root, "20991231").unwrap();
    assert_eq!(day["state"]["假"]["slug"], "假");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn range_header_parsing() {
    assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
    assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
    assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
    assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
    assert_eq!(parse_range("bytes=100-", 100), None);
    assert_eq!(parse_range("bytes=0-", 0), None);
    assert_eq!(parse_range("items=0-1", 100), None);
}

#[test]
fn percent_decoding_handles_chinese_and_drive_paths() {
    assert_eq!(
        percent_decode("E%3A%5C%E5%89%AA%5Ca.mp4").as_deref(),
        Some(r"E:\剪\a.mp4")
    );
    assert_eq!(percent_decode("%ZZ"), None);
    assert_eq!(percent_decode("%E5"), None);
}

#[test]
fn video_only_served_from_inside_root_and_only_mp4() {
    let root = temp_root("video");
    let outside = temp_root("video-outside");
    let previews = temp_root("video-previews");
    std::fs::write(previews.join("p.mp4"), b"pp").unwrap();
    std::fs::write(previews.join("0001.jpg"), b"jj").unwrap();
    std::fs::write(root.join("x.jpg"), b"x").unwrap();
    std::fs::write(root.join("a.mp4"), b"0123456789").unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    std::fs::write(outside.join("b.mp4"), b"x").unwrap();
    let enc = |p: &Path| {
        p.display()
            .to_string()
            .replace('\\', "%5C")
            .replace(':', "%3A")
    };

    let r = serve_video(
        &root,
        &previews,
        &format!("/{}", enc(&root.join("a.mp4"))),
        Some("bytes=2-5"),
    );
    assert_eq!(r.status(), 206);
    assert_eq!(r.body(), b"2345");
    assert_eq!(r.headers()["Content-Range"], "bytes 2-5/10");

    let r = serve_video(
        &root,
        &previews,
        &format!("/{}", enc(&root.join("a.mp4"))),
        None,
    );
    assert_eq!(r.status(), 206);
    assert_eq!(r.body(), b"0123456789");

    assert_eq!(
        serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&root.join("a.txt"))),
            None
        )
        .status(),
        403
    );
    assert_eq!(
        serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&outside.join("b.mp4"))),
            None
        )
        .status(),
        404
    );
    let sneaky = root
        .join("..")
        .join(outside.file_name().unwrap())
        .join("b.mp4");
    assert_eq!(
        serve_video(&root, &previews, &format!("/{}", enc(&sneaky)), None).status(),
        404
    );
    assert_eq!(
        serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&root.join("a.mp4"))),
            Some("bytes=50-")
        )
        .status(),
        416
    );
    // 預覽資料夾：片段和縮圖都能看；成品資料夾的 jpg 不放行
    let r = serve_video(
        &root,
        &previews,
        &format!("/{}", enc(&previews.join("p.mp4"))),
        None,
    );
    assert_eq!(r.status(), 206);
    assert_eq!(r.body(), b"pp");
    let r = serve_video(
        &root,
        &previews,
        &format!("/{}", enc(&previews.join("0001.jpg"))),
        None,
    );
    assert_eq!(r.headers()["Content-Type"], "image/jpeg");
    // 圖片整張回 200，不回 206（WebView2 的 <img> 收到 206 會顯示不出來）
    assert_eq!(r.status(), 200);
    assert_eq!(r.body(), b"jj");
    let r = serve_video(
        &root,
        &previews,
        &format!("/{}", enc(&previews.join("0001.jpg"))),
        Some("bytes=0-0"),
    );
    assert_eq!(
        (r.status().as_u16(), r.body().len()),
        (200, 2),
        "圖片連 Range 都整張給"
    );
    assert_eq!(
        serve_video(
            &root,
            &previews,
            &format!("/{}", enc(&root.join("x.jpg"))),
            None
        )
        .status(),
        404
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
    let _ = std::fs::remove_dir_all(&previews);
}

fn sender(stamp: &str, at: &str) -> Sender {
    Sender {
        by: "PC1".into(),
        at: at.into(),
        stamp: stamp.into(),
    }
}

#[test]
fn request_is_written_whole_with_frames_and_comes_back_as_pending() {
    let root = temp_root("req");
    let name = write_request(
        &root,
        "20261208",
        "合成稿0600",
        26251.657933,
        2591,
        &sender("1", "2026-12-08 10:00:00"),
    )
    .unwrap();
    assert_eq!(name, "合成稿0600__1.json");
    let (pending, results) = load_requests(&root, "20261208");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["frames"], 2591);
    assert_eq!(pending[0]["file"], "合成稿0600__1.json");
    assert!(
        (pending[0]["end"].as_f64().unwrap() - (26251.657933 + 2591.0 * FRAME)).abs() < 0.001
    );
    assert!(results.is_empty());
    // 剪輯程式說錄影還沒錄完
    std::fs::write(
        root.join("requests/20261208/合成稿0600__1.wait.json"),
        r#"{"waiting":"錄影還沒錄完"}"#,
    )
    .unwrap();
    let (pending, _) = load_requests(&root, "20261208");
    assert_eq!(pending.len(), 1, "wait 檔不算另一筆需求");
    assert_eq!(pending[0]["waiting"], "錄影還沒錄完");
    // 太短、太長、空 slug 都擋
    assert!(write_request(&root, "20261208", "x", 1.0, 10, &sender("2", "")).is_err());
    assert!(write_request(&root, "20261208", "x", 1.0, 99_999, &sender("2", "")).is_err());
    assert!(write_request(&root, "20261208", " ", 1.0, 300, &sender("2", "")).is_err());
    assert!(write_request(&root, "20261208", "x", f64::NAN, 300, &sender("2", "")).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn done_results_keep_only_the_latest_request_per_slug() {
    let root = temp_root("done");
    let done = root.join("requests/20261208/done");
    std::fs::create_dir_all(&done).unwrap();
    let put = |stem: &str, at: &str, ok: bool| {
        std::fs::write(
            done.join(format!("{stem}.json")),
            format!(r#"{{"slug":"甲0600","at":"{at}"}}"#),
        )
        .unwrap();
        std::fs::write(
            done.join(format!("{stem}.result.json")),
            format!(r#"{{"ok":{ok}}}"#),
        )
        .unwrap();
    };
    put("甲0600__b", "2026-12-08 10:05:00", true);
    put("甲0600__a", "2026-12-08 10:00:00", false);
    let (pending, results) = load_requests(&root, "20261208");
    assert!(pending.is_empty());
    assert_eq!(results["甲0600"]["result"]["ok"], true);
    assert_eq!(results["甲0600"]["request"]["at"], "2026-12-08 10:05:00");
    // load_day 一起帶出來（重開 App 接得回出片中／結果）
    let day = load_day(&root, "20261208").unwrap();
    assert_eq!(day["results"]["甲0600"]["result"]["ok"], true);
    assert_eq!(day["pending"].as_array().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn preview_names_dates_and_program_output() {
    assert!(valid_name("pv_12-a").is_ok());
    // 同一則同一段＝同一個名字（重用），範圍差 1 毫秒或張數不同就是別的；負的秒數（前一天）也合規則
    let n = media_name("pv", "20261209", 43210.4004, 43300.0, 0);
    assert_eq!(n, "pv20261209_43210400_43300000_0");
    assert_eq!(n, media_name("pv", "20261209", 43210.40041, 43300.0, 0));
    assert_ne!(n, media_name("pv", "20261209", 43210.401, 43300.0, 0));
    assert_ne!(media_name("th", "20261209", 1.0, 2.0, 24), media_name("th", "20261209", 1.0, 2.0, 12));
    assert!(valid_name(&media_name("th", "20261209", -12.5, 30.0, 24)).is_ok());
    for bad in ["", "..\\x", "a/b", "a.mp4", "中文"] {
        assert!(valid_name(bad).is_err(), "{bad}");
    }
    assert_eq!(iso_day("20261208"), "2026-12-08");
    let out = "索引…\n{\"ok\": true, \"out\": \"x.mp4\", \"frames\": 3}\n";
    assert_eq!(last_json_line(out).unwrap()["frames"], 3);
    assert!(last_json_line("Traceback\nboom").is_none());
}

#[test]
fn old_previews_are_trimmed_newest_kept() {
    let dir = temp_root("trim");
    for i in 0..5 {
        std::fs::write(dir.join(format!("p{i}.mp4")), b"x").unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - i * 10);
        std::fs::File::options()
            .write(true)
            .open(dir.join(format!("p{i}.mp4")))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    trim_previews(&dir, 2);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into())
        .collect();
    left.sort();
    assert_eq!(left, ["p3.mp4", "p4.mp4"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn watch_is_running_only_with_a_fresh_beat_and_stopping_when_the_flag_is_down() {
    let root = temp_root("watch");
    let v = watch_view(&root, 1000.0);
    assert_eq!(
        (v["running"].as_bool(), v["lost"].as_bool()),
        (Some(false), Some(false)),
        "沒有狀態檔＝沒在跑"
    );
    let put = |state: &str, beat: f64| {
        std::fs::write(
            root.join("watch.json"),
            format!(r#"{{"state":"{state}","beat":{beat},"pid":7}}"#),
        )
        .unwrap();
    };
    put("running", 990.0);
    let v = watch_view(&root, 1000.0);
    assert_eq!(v["running"], true);
    assert_eq!(v["stopping"], false);
    assert_eq!(v["status"]["pid"], 7);
    std::fs::write(root.join("watch.stop"), "PC1").unwrap();
    assert_eq!(
        watch_view(&root, 1000.0)["stopping"],
        true,
        "按了停止、這一輪還沒做完"
    );
    put("running", 900.0);
    let v = watch_view(&root, 1000.0);
    assert_eq!(
        (
            v["running"].as_bool(),
            v["lost"].as_bool(),
            v["stopping"].as_bool()
        ),
        (Some(false), Some(true), Some(false)),
        "100 秒沒更新＝不在了"
    );
    put("stopped", 999.0);
    let v = watch_view(&root, 1000.0);
    assert_eq!(
        (v["running"].as_bool(), v["lost"].as_bool()),
        (Some(false), Some(false))
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn valid_iso_day_and_evening_old_cutter_hint() {
    assert_eq!(valid_iso_day(" 2026-12-15 ").unwrap(), "2026-12-15");
    assert!(valid_iso_day("20261215").is_err());
    assert!(valid_iso_day("../2026-12-15").is_err());
    let hint = old_cutter_hint("error: invalid choice: 'evening'", r"C:\old");
    assert!(hint.contains("舊版") && hint.contains(r"C:\old"));
}

#[test]
fn explorer_reveal_arg_keeps_select_flag_outside_quotes_for_spaces_and_commas() {
    assert_eq!(
        explorer_reveal_arg(r"E:\自動剪輯\1217\1600\最新》合成標題 有空白,逗號.mp4", true),
        r#"/select,"E:\自動剪輯\1217\1600\最新》合成標題 有空白,逗號.mp4""#
    );
    assert_eq!(
        explorer_reveal_arg(r"E:\自動剪輯\1217\1600", false),
        r#""E:\自動剪輯\1217\1600""#
    );
    // 即使路徑混入斜線也能統一轉成 explorer 認得的反斜線
    assert_eq!(
        explorer_reveal_arg("E:/自動剪輯/1217/1600/合成 檔.mp4", true),
        r#"/select,"E:\自動剪輯\1217\1600\合成 檔.mp4""#
    );
}

#[test]
fn resolve_reveal_target_selects_file_or_falls_back_to_nearest_parent_inside_root() {
    let root = temp_root("reveal");
    let outside = temp_root("reveal-outside");
    let show_dir = root.join("1217").join("1600");
    std::fs::create_dir_all(&show_dir).unwrap();
    let clip = show_dir.join("合成 標題.mp4");
    std::fs::write(&clip, b"mp4").unwrap();
    let outside_file = outside.join("secret.txt");
    std::fs::write(&outside_file, b"x").unwrap();

    // 檔案存在：回傳檔案本身
    let p_file = resolve_reveal_target(&root, &clip.display().to_string()).unwrap();
    assert!(p_file.is_file());
    assert_eq!(p_file, std::fs::canonicalize(&clip).unwrap());

    // 檔案不存在但所屬節次資料夾存在：退回節次資料夾而非 root
    let missing = show_dir.join("已搬走.mp4");
    let p_parent = resolve_reveal_target(&root, &missing.display().to_string()).unwrap();
    assert!(p_parent.is_dir());
    assert_eq!(p_parent, std::fs::canonicalize(&show_dir).unwrap());

    // 空路徑：開 root
    let p_root = resolve_reveal_target(&root, "").unwrap();
    assert_eq!(p_root, std::fs::canonicalize(&root).unwrap());

    // root 外部既有檔案：拒絕
    assert!(resolve_reveal_target(&root, &outside_file.display().to_string()).is_err());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn load_day_and_watch_view_expose_delivery_progress_alerts_and_wake_flag() {
    let root = temp_root("deliver-state");
    std::fs::create_dir_all(root.join("delivered")).unwrap();
    std::fs::write(
        root.join("config.json"),
        r#"{"deliver_root":"\\\\nas\\upload"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("delivered").join("20261217.json"),
        r#"{"合成稿1800":{"status":"error","error_kind":"disk_full","error":"空間不足"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("delivered").join("active.json"),
        r#"{"day":"20261217","slug":"合成進行1800","percent":45}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("delivered").join("alert.json"),
        r#"{"20261217|合成稿1800":{"slug":"合成稿1800","error_kind":"disk_full","error":"空間不足"}}"#,
    )
    .unwrap();

    let day = load_day(&root, "20261217").unwrap();
    assert_eq!(day["deliver_enabled"], true);
    assert_eq!(day["delivered"]["合成稿1800"]["error_kind"], "disk_full");
    assert_eq!(day["delivering"]["percent"], 45);

    // 即使 config.json 沒有 deliver_root，只要 App 設定有填 deliver_root 也應啟用搬移顯示
    let root2 = temp_root("deliver-from-app-cfg");
    let day_off = load_day_with_deliver(&root2, "20261217", "").unwrap();
    assert_eq!(day_off["deliver_enabled"], false);
    let day_on = load_day_with_deliver(&root2, "20261217", r"\\nas\upload").unwrap();
    assert_eq!(day_on["deliver_enabled"], true);
    let _ = std::fs::remove_dir_all(&root2);

    let w = watch_view(&root, 1000.0);
    assert_eq!(w["deliver_alerts"]["20261217|合成稿1800"]["error_kind"], "disk_full");
    assert_eq!(w["delivering"]["slug"], "合成進行1800");

    // 存審查結果應自動觸發 .wake 喚醒旗標
    save_review(&root, "20261217", "合成喚醒1800", "對", None, "PC1", "2026-12-17T18:40:00").unwrap();
    assert!(root.join("delivered").join(".wake").is_file());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn save_review_deliver_stop_preserves_verdict_and_filters_stale_watch_alerts() {
    let root = temp_root("deliver-stop");
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::create_dir_all(root.join("delivered")).unwrap();
    std::fs::write(
        root.join("state").join("20261217.json"),
        serde_json::json!({
            "人工停止1800": { "status": "已剪輯", "check": "人工", "output": "E:\\a.mp4", "start": 64800.0 },
            "撤回對1800": { "status": "已剪輯", "check": "對上", "output": "E:\\b.mp4", "start": 64860.0 },
            "保留告警1800": { "status": "已剪輯", "check": "人工", "output": "E:\\c.mp4", "start": 64920.0 }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        root.join("delivered").join("alert.json"),
        serde_json::json!({
            "20261217|人工停止1800": { "day": "20261217", "slug": "人工停止1800", "error_kind": "disk_full", "error": "滿碟" },
            "20261217|撤回對1800": { "day": "20261217", "slug": "撤回對1800", "error_kind": "disk_full", "error": "滿碟" },
            "20261217|保留告警1800": { "day": "20261217", "slug": "保留告警1800", "error_kind": "disk_full", "error": "滿碟" },
            "20261216|跨日告警2400": { "day": "20261216", "slug": "跨日告警2400", "error_kind": "io_error", "error": "斷線" }
        })
        .to_string(),
    )
    .unwrap();

    // 停止搬移保留「重剪」與寫入 deliver: "stop" + .wake
    save_review(&root, "20261217", "人工停止1800", "重剪", Some("stop"), "PC1", "2026-12-17T18:40:00").unwrap();
    assert!(root.join("delivered").join(".wake").is_file());
    let rev = load_day(&root, "20261217").unwrap()["reviews"]["人工停止1800"].clone();
    assert_eq!(rev["verdict"], "重剪");
    assert_eq!(rev["deliver"], "stop");

    // 再次送出「重剪」（deliver: None）仍保留 deliver: "stop"，直到新片重剪成功或按「對」／繼續搬移
    save_review(&root, "20261217", "人工停止1800", "重剪", None, "PC1", "2026-12-17T18:41:00").unwrap();
    let rev2 = load_day(&root, "20261217").unwrap()["reviews"]["人工停止1800"].clone();
    assert_eq!(rev2["deliver"], "stop");

    // 無 verdict 時按停止搬移仍會建立 review 檔；之後恢復搬移則刪檔
    save_review(&root, "20261217", "無判斷停止1800", "", Some("stop"), "PC1", "2026-12-17T18:41:00").unwrap();
    assert_eq!(load_day(&root, "20261217").unwrap()["reviews"]["無判斷停止1800"]["deliver"], "stop");
    save_review(&root, "20261217", "無判斷停止1800", "", Some(""), "PC1", "2026-12-17T18:42:00").unwrap();
    assert!(load_day(&root, "20261217").unwrap()["reviews"].get("無判斷停止1800").is_none());

    // 即使背景 watch 未啟動，watch_view() 仍立即過濾已停止與已撤回「對」的告警，但保留其他與跨日告警
    let w = watch_view(&root, 1000.0);
    let alerts = w["deliver_alerts"].as_object().unwrap();
    assert!(!alerts.contains_key("20261217|人工停止1800"));
    assert!(!alerts.contains_key("20261217|撤回對1800"));
    assert!(alerts.contains_key("20261217|保留告警1800"));
    assert!(alerts.contains_key("20261216|跨日告警2400"));

    // 按「對」（deliver: None）會清除 deliver: "stop"
    save_review(&root, "20261217", "人工停止1800", "對", None, "PC1", "2026-12-17T18:43:00").unwrap();
    let rev3 = load_day(&root, "20261217").unwrap()["reviews"]["人工停止1800"].clone();
    assert_eq!(rev3["verdict"], "對");
    assert!(rev3.get("deliver").is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cleanup_part_mp4s_removes_only_incomplete_evening_files() {
    let dir = temp_root("evening-part");
    std::fs::write(dir.join("1228_合成晚報_1.mp4"), b"done").unwrap();
    std::fs::write(dir.join("1228_合成晚報_2.part.mp4"), b"half").unwrap();
    std::fs::write(dir.join("1228_合成晚報_1.jpg"), b"thumb").unwrap();
    std::fs::write(dir.join("evening_plan.json"), b"{}").unwrap();

    assert_eq!(cleanup_part_mp4s(&dir), 1);
    assert!(dir.join("1228_合成晚報_1.mp4").is_file());
    assert!(!dir.join("1228_合成晚報_2.part.mp4").exists());
    assert!(dir.join("1228_合成晚報_1.jpg").is_file());
    assert!(dir.join("evening_plan.json").is_file());

    // 不存在的資料夾回 0，不報錯
    assert_eq!(cleanup_part_mp4s(&dir.join("missing")), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn evening_cut_state_prevents_overlap_and_tracks_cancel() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let mut st = EveningCutState::default();
    assert_eq!(st.take_for_cancel(), None);

    let flag = Arc::new(AtomicBool::new(false));
    st.register(1234, Arc::clone(&flag)).unwrap();
    assert!(st.register(5678, Arc::new(AtomicBool::new(false))).is_err());

    assert_eq!(st.take_for_cancel(), Some(1234));
    assert!(flag.load(Ordering::SeqCst));

    // 不同 PID 不得清掉現行工作
    st.clear_if_pid(5678);
    assert_eq!(st.take_for_cancel(), Some(1234));

    st.clear_if_pid(1234);
    assert_eq!(st.take_for_cancel(), None);
}

#[test]
fn write_request_creates_wake_flag() {
    let root = temp_root("req-wake");
    write_request(
        &root,
        "20261231",
        "合成喚醒2200",
        79500.0,
        1800,
        &sender("1", "2026-12-31 22:05:00"),
    )
    .unwrap();
    assert!(root.join("delivered").join(".wake").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reuse_media_skips_clamped_memos_and_reuses_normal_memos() {
    let dir = temp_root("clamped-memo");
    let media_file = dir.join("pv.mp4");
    std::fs::write(&media_file, b"mp4").unwrap();

    let memo_clamped = dir.join("pv_clamped.json");
    let clamped_val = serde_json::json!({ "ok": true, "out": "pv.mp4", "clamped_to": 79200.0 });
    std::fs::write(&memo_clamped, clamped_val.to_string()).unwrap();
    assert!(is_clamped_media(&clamped_val));
    assert!(reuse_media(&memo_clamped, &media_file).is_none());

    let memo_null = dir.join("pv_null.json");
    let null_val = serde_json::json!({ "ok": true, "out": "pv.mp4", "clamped_to": null });
    std::fs::write(&memo_null, null_val.to_string()).unwrap();
    assert!(!is_clamped_media(&null_val));
    assert!(reuse_media(&memo_null, &media_file).is_some());

    let memo_ok = dir.join("pv_ok.json");
    let ok_val = serde_json::json!({ "ok": true, "out": "pv.mp4" });
    std::fs::write(&memo_ok, ok_val.to_string()).unwrap();
    assert!(!is_clamped_media(&ok_val));
    assert!(reuse_media(&memo_ok, &media_file).is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_request_same_second_generates_unique_ascending_filenames_without_wait_collision() {
    let root = temp_root("req-same-sec");
    let who = sender("20261231-220500_123", "2026-12-31 22:05:00");
    let n1 = write_request(&root, "20261231", "合成改單2200", 79500.0, 1800, &who).unwrap();
    let req_dir = root.join("requests/20261231");
    let wait1 = req_dir.join(n1.replace(".json", ".wait.json"));
    std::fs::write(&wait1, r#"{"waiting":"ch04 未封檔"}"#).unwrap();

    // Same sender stamp & `at` -> unique filename with `_001` suffix (lexicographically > `.json`)
    let n2 = write_request(&root, "20261231", "合成改單2200", 79530.0, 1800, &who).unwrap();
    assert_ne!(n1, n2);
    assert!(n2 > n1, "第二筆檔名字典序必須大於第一筆：{n2} vs {n1}");
    assert!(req_dir.join(&n1).is_file());
    assert!(wait1.is_file());
    assert!(!req_dir.join(n2.replace(".json", ".wait.json")).exists());

    let (pending, _) = load_requests(&root, "20261231");
    assert_eq!(pending.len(), 2);

    // Done tie-breaking with identical `at` picks lexicographically newer file
    let done = req_dir.join("done");
    std::fs::create_dir_all(&done).unwrap();
    let put_done = |name: &str, start: f64| {
        let stem = name.strip_suffix(".json").unwrap();
        std::fs::write(
            done.join(name),
            format!(r#"{{"slug":"合成改單2200","at":"2026-12-31 22:05:00","start":{start}}}"#),
        )
        .unwrap();
        std::fs::write(done.join(format!("{stem}.result.json")), r#"{"ok":true}"#).unwrap();
    };
    put_done(&n2, 79530.0);
    put_done(&n1, 79500.0);
    let (_, results) = load_requests(&root, "20261231");
    assert_eq!(results["合成改單2200"]["request"]["start"], 79530.0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cancel_requests_clears_pending_wait_and_only_temporary_recut_review() {
    let root = temp_root("cancel-req");
    let day = "20261231";
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::write(
        root.join("state/20261231.json"),
        serde_json::json!({
            "合成等待A": { "slug": "合成等待A", "status": "等待中" },
            "合成已剪B": { "slug": "合成已剪B", "status": "已剪輯", "check": "對上", "output": "E:\\b.mp4" },
            "合成等停C": { "slug": "合成等停C", "status": "等待中" }
        })
        .to_string(),
    )
    .unwrap();

    // Case A: waiting story with temporary 重剪 review (no deliver: stop)
    let n_a = write_request(&root, day, "合成等待A", 79500.0, 1800, &sender("1", "2026-12-31 22:05:00")).unwrap();
    std::fs::write(
        root.join("requests").join(day).join(n_a.replace(".json", ".wait.json")),
        r#"{"waiting":"x"}"#,
    )
    .unwrap();
    save_review(&root, day, "合成等待A", "重剪", None, "PC1", "2026-12-31T22:05:00").unwrap();

    // Case B: DONE story with 重剪 + deliver: stop
    let n_b = write_request(&root, day, "合成已剪B", 79500.0, 1800, &sender("2", "2026-12-31 22:06:00")).unwrap();
    std::fs::write(
        root.join("requests").join(day).join(n_b.replace(".json", ".wait.json")),
        r#"{"waiting":"x"}"#,
    )
    .unwrap();
    save_review(&root, day, "合成已剪B", "重剪", Some("stop"), "PC1", "2026-12-31T22:06:00").unwrap();

    // Case C: waiting story that ALSO has deliver: stop -> MUST NOT delete review
    let n_c = write_request(&root, day, "合成等停C", 79500.0, 1800, &sender("3", "2026-12-31 22:07:00")).unwrap();
    save_review(&root, day, "合成等停C", "重剪", Some("stop"), "PC1", "2026-12-31T22:07:00").unwrap();

    let wake = root.join("delivered/.wake");
    let _ = std::fs::remove_file(&wake);

    // Case A cancelled -> pending, wait gone, done/result cancelled=true, temp review cleared, .wake created
    assert_eq!(cancel_requests(&root, day, "合成等待A", "PC1", "2026-12-31 22:08:00").unwrap(), 1);
    assert!(wake.is_file());
    assert!(!root.join("requests").join(day).join(&n_a).exists());
    assert!(!root.join("requests").join(day).join(n_a.replace(".json", ".wait.json")).exists());
    let done_res_a = read_json(
        &root.join("requests").join(day).join("done").join(n_a.replace(".json", ".result.json")),
    )
    .unwrap();
    assert_eq!(done_res_a["cancelled"], true);
    assert_eq!(done_res_a["ok"], false);
    assert!(load_day(&root, day).unwrap()["reviews"].get("合成等待A").is_none());

    // Case B cancelled -> pending & wait gone, deliver:stop review preserved
    assert_eq!(cancel_requests(&root, day, "合成已剪B", "PC1", "2026-12-31 22:08:00").unwrap(), 1);
    assert!(!root.join("requests").join(day).join(&n_b).exists());
    assert!(!root.join("requests").join(day).join(n_b.replace(".json", ".wait.json")).exists());
    let rev_b = load_day(&root, day).unwrap()["reviews"]["合成已剪B"].clone();
    assert_eq!(rev_b["verdict"], "重剪");
    assert_eq!(rev_b["deliver"], "stop");

    // Case C cancelled -> deliver:stop preserved even on waiting status
    assert_eq!(cancel_requests(&root, day, "合成等停C", "PC1", "2026-12-31 22:08:00").unwrap(), 1);
    assert!(!root.join("requests").join(day).join(&n_c).exists());
    let rev_c = load_day(&root, day).unwrap()["reviews"]["合成等停C"].clone();
    assert_eq!(rev_c["deliver"], "stop");

    // Case D: cancelling when no pending requests returns Ok(0) and preserves review
    assert_eq!(cancel_requests(&root, day, "合成已剪B", "PC1", "2026-12-31 22:09:00").unwrap(), 0);
    assert_eq!(load_day(&root, day).unwrap()["reviews"]["合成已剪B"]["deliver"], "stop");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cut_marks_cache_requires_non_clamped_preview_memo() {
    let dir = temp_root("marks-cache");
    let clip = dir.join("pv20261231_1000_2000_0.mp4");
    let pv_memo = dir.join("pv20261231_1000_2000_0.json");
    let marks_memo = dir.join("pv20261231_1000_2000_0.marks.json");
    std::fs::write(&clip, b"mp4").unwrap();
    let sample_marks = serde_json::json!({ "ok": true, "cuts": [10], "wave": "w.png" });

    // 1) pv_memo missing (clamped preview) -> cannot reuse or write; stale marks memo removed
    std::fs::write(&marks_memo, sample_marks.to_string()).unwrap();
    assert!(!preview_memo_allows_marks_cache(&pv_memo));
    assert!(reuse_marks_cache(&pv_memo, &marks_memo, &clip).is_none());
    assert!(!remember_marks_cache(&pv_memo, &marks_memo, &sample_marks));
    assert!(!marks_memo.exists(), "截斷預覽時應清除過期 marks memo");

    // 2) pv_memo exists but clamped_to != null -> still rejected
    std::fs::write(
        &pv_memo,
        serde_json::json!({ "ok": true, "clamped_to": 79200.0 }).to_string(),
    )
    .unwrap();
    assert!(!preview_memo_allows_marks_cache(&pv_memo));
    assert!(!remember_marks_cache(&pv_memo, &marks_memo, &sample_marks));
    assert!(!marks_memo.exists());

    // 3) pv_memo exists and NOT clamped -> write and reuse succeed
    std::fs::write(
        &pv_memo,
        serde_json::json!({ "ok": true, "out": clip.display().to_string() }).to_string(),
    )
    .unwrap();
    assert!(preview_memo_allows_marks_cache(&pv_memo));
    assert!(remember_marks_cache(&pv_memo, &marks_memo, &sample_marks));
    assert!(marks_memo.is_file());
    let reused = reuse_marks_cache(&pv_memo, &marks_memo, &clip).unwrap();
    assert_eq!(reused["cuts"], serde_json::json!([10]));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn watch_view_detects_outdated_only_on_same_host() {
    let root = temp_root("watch-outdated");
    let write_watch = |val: serde_json::Value| {
        std::fs::write(root.join("watch.json"), val.to_string()).unwrap();
    };

    // Same host, missing version -> outdated=true
    write_watch(serde_json::json!({ "state": "running", "beat": 990.0, "host": "LOCAL-PC" }));
    let v1 = watch_view_with(&root, 1000.0, "0.5.24", "LOCAL-PC");
    assert_eq!((v1["running"].as_bool(), v1["same_host"].as_bool(), v1["outdated"].as_bool()), (Some(true), Some(true), Some(true)));
    assert_eq!(v1["expected_version"], "0.5.24");

    // Same host, older version -> outdated=true
    write_watch(serde_json::json!({ "state": "running", "beat": 990.0, "host": "LOCAL-PC", "version": "0.5.23" }));
    let v2 = watch_view_with(&root, 1000.0, "0.5.24", "LOCAL-PC");
    assert_eq!(v2["outdated"], true);

    // Same host, matching version -> outdated=false
    write_watch(serde_json::json!({ "state": "running", "beat": 990.0, "host": "LOCAL-PC", "version": "0.5.24" }));
    let v3 = watch_view_with(&root, 1000.0, "0.5.24", "LOCAL-PC");
    assert_eq!(v3["outdated"], false);

    // Different host (shared folder) -> same_host=false, outdated=false
    write_watch(serde_json::json!({ "state": "running", "beat": 990.0, "host": "OTHER-PC", "version": "0.5.20" }));
    let v4 = watch_view_with(&root, 1000.0, "0.5.24", "LOCAL-PC");
    assert_eq!((v4["same_host"].as_bool(), v4["outdated"].as_bool()), (Some(false), Some(false)));

    // Not running -> outdated=false even on same host
    write_watch(serde_json::json!({ "state": "stopped", "beat": 990.0, "host": "LOCAL-PC", "version": "0.5.20" }));
    let v5 = watch_view_with(&root, 1000.0, "0.5.24", "LOCAL-PC");
    assert_eq!((v5["running"].as_bool(), v5["outdated"].as_bool()), (Some(false), Some(false)));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cancel_requests_rejects_in_flight_render_without_wait_file_when_watch_running() {
    let root = temp_root("cancel-inflight");
    let day = "20261231";
    let sender = |stamp: &str, at: &str| Sender {
        stamp: stamp.into(),
        by: "PC1".into(),
        at: at.into(),
    };
    let req_dir = root.join("requests").join(day);

    // 1) No .wait.json, at = 30s ago, watch running -> MUST reject cancellation
    std::fs::write(
        root.join("watch.json"),
        serde_json::json!({ "state": "running", "beat": 990.0 }).to_string(),
    )
    .unwrap();
    let n1 = write_request(&root, day, "合成轉檔中A", 79500.0, 1800, &sender("1", "2026-12-31 22:05:00")).unwrap();
    let err = cancel_requests_at(&root, day, "合成轉檔中A", "PC1", "2026-12-31 22:05:30", 1000.0)
        .expect_err("無 .wait.json 且 watch 運作中未逾時應拒絕取消");
    assert!(err.contains("已經開始轉檔出片，無法取消"), "{err}");
    assert!(req_dir.join(&n1).is_file(), "被拒絕取消時不可動到需求檔");

    // 2) With .wait.json, 30s ago, watch running -> allowed
    std::fs::write(req_dir.join(n1.replace(".json", ".wait.json")), r#"{"waiting":"x"}"#).unwrap();
    assert_eq!(cancel_requests_at(&root, day, "合成轉檔中A", "PC1", "2026-12-31 22:05:30", 1000.0).unwrap(), 1);

    // 3) No .wait.json, at = 210s ago (stale > 120s), watch running -> allowed
    let n2 = write_request(&root, day, "合成逾時B", 79500.0, 1800, &sender("2", "2026-12-31 22:02:00")).unwrap();
    assert_eq!(cancel_requests_at(&root, day, "合成逾時B", "PC1", "2026-12-31 22:05:30", 1000.0).unwrap(), 1);
    assert!(!req_dir.join(&n2).exists());

    // 4) No .wait.json, 30s ago, watch stopped or beat expired -> allowed
    std::fs::write(
        root.join("watch.json"),
        serde_json::json!({ "state": "stopped", "beat": 990.0 }).to_string(),
    )
    .unwrap();
    let n3 = write_request(&root, day, "合成停看C", 79500.0, 1800, &sender("3", "2026-12-31 22:05:00")).unwrap();
    assert_eq!(cancel_requests_at(&root, day, "合成停看C", "PC1", "2026-12-31 22:05:30", 1000.0).unwrap(), 1);
    assert!(!req_dir.join(&n3).exists());

    std::fs::write(
        root.join("watch.json"),
        serde_json::json!({ "state": "running", "beat": 900.0 }).to_string(),
    )
    .unwrap();
    let n4 = write_request(&root, day, "合成斷心跳D", 79500.0, 1800, &sender("4", "2026-12-31 22:05:00")).unwrap();
    assert_eq!(cancel_requests_at(&root, day, "合成斷心跳D", "PC1", "2026-12-31 22:05:30", 1000.0).unwrap(), 1);
    assert!(!req_dir.join(&n4).exists());

    let _ = std::fs::remove_dir_all(&root);
}
