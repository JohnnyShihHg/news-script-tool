use super::*;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

mod top_block_tests {
    use super::super::*;

    /// 11/14 APPR 的樣子：第一列留空，接著五則早班稿，再來空白列和別的稿。
    #[test]
    fn leading_blank_rows_are_skipped_and_the_next_blank_ends_the_block() {
        let rows = ["", "合成早班甲0600", "合成早班乙0630", "合成早班丙0700", "合成早班丁0730", "合成早班戊0800", "", "", "XX九合一快報"];
        let mut taken = Vec::new();
        for slug in rows {
            match top_block_step(taken.len(), slug) {
                TopBlockStep::Skip => continue,
                TopBlockStep::Stop => break,
                TopBlockStep::Take => taken.push(slug),
            }
        }
        assert_eq!(taken, ["合成早班甲0600", "合成早班乙0630", "合成早班丙0700", "合成早班丁0730", "合成早班戊0800"]);
    }
}

#[test]
fn pasv_replies_parse_to_an_address() {
    let addr = parse_pasv("Entering Passive Mode (192,0,2,1,195,80).").unwrap();
    assert_eq!(addr, "192.0.2.1:50000".parse().unwrap());
    assert!(parse_pasv("Entering Passive Mode").is_none());
    assert!(parse_pasv("(1,2,3)").is_none());
}

/// 一台照台內 iNEWS 行為寫的假 FTP 伺服器。`queues` 是 CWD 路徑 → LIST 內容；
/// `stories` 是 RETR 名稱 → NSML。收到的每一行指令都記在 `log`。
struct FakeServer {
    port: u16,
    log: Arc<Mutex<Vec<Vec<u8>>>>,
    retrs: Arc<Mutex<usize>>,
    queues: Arc<Mutex<HashMap<String, String>>>,
    stories: Arc<Mutex<HashMap<String, String>>>,
}

fn reply(w: &mut TcpStream, s: &str) {
    w.write_all(s.as_bytes()).unwrap();
}

impl FakeServer {
    /// `drop_after` = 第幾個指令之後直接斷線（模擬閒置被踢），只發生一次。
    fn start(
        queues: HashMap<String, String>,
        stories: HashMap<String, String>,
        drop_after: Option<usize>,
    ) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let retrs = Arc::new(Mutex::new(0));
        let (log2, retrs2) = (log.clone(), retrs.clone());
        let queues = Arc::new(Mutex::new(queues));
        let stories = Arc::new(Mutex::new(stories));
        let (queues2, stories2) = (queues.clone(), stories.clone());
        std::thread::spawn(move || {
            let (queues, stories) = (queues2, stories2);
            let mut dropped = false;
            for conn in listener.incoming() {
                let Ok(mut ctrl) = conn else { return };
                let mut reader = BufReader::new(ctrl.try_clone().unwrap());
                reply(&mut ctrl, "220 NEWS Rxnet (ftp server) 3.5.0.121\r\n");
                let mut cwd = String::new();
                let mut data_listener: Option<TcpListener> = None;
                let mut count = 0;
                loop {
                    let mut raw = Vec::new();
                    if reader.read_until(b'\n', &mut raw).unwrap_or(0) == 0 {
                        break;
                    }
                    crate::lock_or_recover(&log2).push(raw.clone());
                    count += 1;
                    if !dropped && drop_after == Some(count) {
                        dropped = true;
                        break;
                    }
                    let line = String::from_utf8_lossy(&raw).trim_end().to_string();
                    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
                        reply(&mut ctrl, "500 not recognized\r\n");
                        continue;
                    }
                    let (cmd, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
                    match cmd {
                        "USER" => reply(&mut ctrl, "331 password required\r\n"),
                        "PASS" if arg == "secret" => {
                            reply(&mut ctrl, "230-Welcome\r\n230-to iNEWS\r\n230 logged in\r\n")
                        }
                        "PASS" => reply(&mut ctrl, "530 login incorrect\r\n"),
                        "TYPE" => reply(&mut ctrl, "200 type set\r\n"),
                        "SITE" if arg == "FORMAT=3NSML" => reply(&mut ctrl, "200 format set\r\n"),
                        "SITE" => reply(&mut ctrl, "501 not supported\r\n"),
                        "CWD" if queues.lock().unwrap().contains_key(arg) => {
                            cwd = arg.to_string();
                            reply(&mut ctrl, "250 ok\r\n")
                        }
                        "CWD" => reply(&mut ctrl, "550 no such directory\r\n"),
                        "PASV" => {
                            let l = TcpListener::bind("127.0.0.1:0").unwrap();
                            let p = l.local_addr().unwrap().port();
                            data_listener = Some(l);
                            reply(&mut ctrl, &format!("227 Entering Passive Mode (127,0,0,1,{},{})\r\n", p / 256, p % 256));
                        }
                        "LIST" | "RETR" => {
                            let body = if cmd == "LIST" {
                                queues.lock().unwrap().get(&cwd).cloned().filter(|b| !b.is_empty())
                            } else {
                                *crate::lock_or_recover(&retrs2) += 1;
                                crate::lock_or_recover(&stories).get(arg).cloned()
                            };
                            let l = data_listener.take().unwrap();
                            match body {
                                None => reply(&mut ctrl, "550 empty\r\n"),
                                Some(b) => {
                                    reply(&mut ctrl, "150 opening data connection\r\n");
                                    let (mut d, _) = l.accept().unwrap();
                                    d.write_all(b.as_bytes()).unwrap();
                                    drop(d);
                                    reply(&mut ctrl, "226 transfer complete\r\n");
                                }
                            }
                        }
                        "QUIT" => {
                            reply(&mut ctrl, "221 bye\r\n");
                            break;
                        }
                        _ => reply(&mut ctrl, "500 not recognized\r\n"),
                    }
                }
            }
        });
        FakeServer { port, log, retrs, queues, stories }
    }

    /// 換掉一個 queue 的內容（模擬製作人改 rundown）。`rows` = (ID, slug, NSML)。
    fn set_queue(&self, path: &str, rows: &[(String, String, String)]) {
        let mut list = String::new();
        let mut stories = self.stories.lock().unwrap();
        for (id, slug, nsml) in rows {
            list.push_str(&list_line(false, id, slug));
            stories.insert(format!("{id} {slug}"), nsml.clone());
        }
        self.queues.lock().unwrap().insert(path.to_string(), list);
    }

    fn commands(&self) -> Vec<String> {
        crate::lock_or_recover(&self.log).iter().map(|l| String::from_utf8_lossy(l).trim_end().to_string()).collect()
    }
}

fn cfg(port: u16) -> InewsConfig {
    InewsConfig { server: "127.0.0.1".into(), port, ..InewsConfig::default() }
}

fn creds(pass: &str) -> Credentials {
    Credentials { user: "tester".into(), pass: pass.into() }
}

fn list_line(floated: bool, id: &str, slug: &str) -> String {
    format!("-{}-------- 1 1     0 Oct 25 06:19  {id} {slug}\r\n", if floated { "f" } else { "-" })
}

fn story(page: &str, title: &str, total: u32, cume: &str, style: &str) -> String {
    format!(
        "<nsml><fields><string id=\"page-number\">{page}</string><string id=\"title\">{title}</string>\
         <string id=\"v-style\">{style}</string><duration id=\"total-time\">{total}</duration>\
         <string id=\"cume-time\">{cume}</string></fields><body><p><a idref=\"0\"/></p><p>{title}的合成內文。</p><p></p></body>\
         <aeset><ae id=\"0\"><ap>[BAR_合成大]</ap><ap>T2{title}標題</ap></ae></aeset></nsml>"
    )
}

/// 0800 與 0900 兩節的假伺服器。0900 的第一個硬時間是 08:55:00。
fn two_shows(drop_after: Option<usize>) -> FakeServer {
    let mut queues = HashMap::new();
    let mut stories = HashMap::new();
    queues.insert(
        "51新聞台.SHOWS".to_string(),
        "d--------- 1 d    27 Apr 30  2025 .0800\r\nd--------- 1 d    27 Apr 30  2025 .0900\r\nd--------- 1 d    27 Apr 30  2025 .README\r\n"
            .to_string(),
    );
    let mut add = |queue: &str, rows: &[(bool, &str, String)]| {
        let mut list = String::new();
        for (floated, id, nsml) in rows {
            let slug = format!("稿{}", &id[id.len() - 2..]);
            list.push_str(&list_line(*floated, id, &slug));
            stories.insert(format!("{id} {slug}"), nsml.clone());
        }
        queues.insert(queue.to_string(), list);
    };
    add(
        "51新聞台.SHOWS.0800.ONAIR",
        &[
            (false, "0000000A:00000001:00000A01", story("", "大片頭", 60, "＠28500", "")),
            (false, "0000000A:00000002:00000A02", story("A1", "合成早安稿0800", 120, "", "SOT")),
            (true, "0000000A:00000003:00000A03", story("", "合成框", 30, "", "")),
            (false, "0000000A:00000004:00000A04", story("A2", "合成第二則0800", 90, "", "SOT")),
            (false, "0000000A:00000005:00000A05", story("", "下節預告三", 30, "", "")),
            (false, "0000000A:00000006:00000A06", story("=========", "=CM 3==", 300, "＠31800", "")),
            (false, "0000000A:00000007:00000A07", story("C1", "合成預備稿0800", 60, "", "SOT")),
        ],
    );
    add(
        "51新聞台.SHOWS.0900.ONAIR",
        &[
            (false, "0000000B:00000001:00000B01", story("", "大片頭", 60, "＠32100", "")),
            (false, "0000000B:00000002:00000B02", story("A1", "合成九點稿0900", 120, "", "SOT")),
        ],
    );
    FakeServer::start(queues, stories, drop_after)
}

/// `two_shows` 再加一個停播的 1000：只有「關鍵KS」開頭、沒有樣式的列。
fn with_program() -> FakeServer {
    let mut queues = HashMap::new();
    let mut stories = HashMap::new();
    queues.insert(
        "51新聞台.SHOWS".to_string(),
        "d--------- 1 d    27 Apr 30  2025 .0800\r\nd--------- 1 d    27 Apr 30  2025 .0900\r\nd--------- 1 d    27 Apr 30  2025 .1000\r\n"
            .to_string(),
    );
    let mut add = |queue: &str, rows: &[(&str, String)]| {
        let mut list = String::new();
        for (id, nsml) in rows {
            let slug = format!("稿{}", &id[id.len() - 2..]);
            list.push_str(&list_line(false, id, &slug));
            stories.insert(format!("{id} {slug}"), nsml.clone());
        }
        queues.insert(queue.to_string(), list);
    };
    add("51新聞台.SHOWS.0800.ONAIR", &[
        ("0000000A:00000001:00000A01", story("", "大片頭", 60, "＠28500", "")),
        ("0000000A:00000002:00000A02", story("A1", "合成早安稿0800", 120, "", "SOT")),
    ]);
    add("51新聞台.SHOWS.0900.ONAIR", &[
        ("0000000B:00000001:00000B01", story("", "大片頭", 60, "＠32100", "")),
        ("0000000B:00000002:00000B02", story("A1", "合成九點稿0900", 120, "", "SOT")),
        ("0000000B:00000003:00000B03", story("B1", "合成九點半稿0900", 120, "＠35400", "SOT")),
    ]);
    add("51新聞台.SHOWS.1000.ONAIR", &[
        ("0000000C:00000001:00000C01", story("", "關鍵KS美中AI技術戰", 600, "", "")),
        ("0000000C:00000002:00000C02", story("", "關鍵KS台海局勢", 600, "", "")),
    ]);
    FakeServer::start(queues, stories, None)
}

#[test]
fn an_off_air_program_ends_the_show_on_the_hour_and_adds_its_divider_after_the_sweep() {
    let server = with_program();
    let mut state = InewsState::default();
    let c = cfg(server.port);
    let auto = |start| FetchMode::Auto { session_start: start };
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 30 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.show, "0900");
    assert_eq!(r.meta.range_end, "10:00:00");
    assert!(!r.meta.off_air);
    // 10:00:30 換到停播的 1000：0900 最後同步，1000 的關鍵KS 列不匯入。
    let r = state.fetch(&c, &creds("secret"), 10 * 3600 + 30, auto(false)).unwrap();
    assert_eq!(r.meta.show, "1000");
    assert!(r.meta.off_air);
    assert_eq!(r.meta.program.as_deref(), Some("關鍵時刻"));
    assert!(r.meta.stories.iter().all(|s| s.show == "0900"), "{:?}", r.meta.stories);
    assert_eq!(r.meta.switched_from.as_deref(), Some("0900"));
    assert_eq!(r.meta.program_divider, None);
    // 10:10 補掃 0900，帶出節目分隔線。
    let r = state.fetch(&c, &creds("secret"), 10 * 3600 + 10 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("0900"));
    assert_eq!(r.meta.program_divider.as_deref(), Some("==== 10 關鍵時刻 ===="));
    assert!(r.meta.stories.iter().all(|s| s.show == "0900"));
    assert!(r.log_line.contains("1000 停播節次（關鍵時刻），不匯入"), "{}", r.log_line);
    // 只補掃一次。
    let r = state.fetch(&c, &creds("secret"), 10 * 3600 + 11 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    assert!(r.files.is_empty());
}

/// 0800 有一則長度 0:00 的直進（07:58:00 開始）；0900 跟 `two_shows` 一樣。
fn live_show() -> FakeServer {
    let mut queues = HashMap::new();
    let mut stories = HashMap::new();
    queues.insert(
        "51新聞台.SHOWS".to_string(),
        "d--------- 1 d    27 Apr 30  2025 .0800\r\nd--------- 1 d    27 Apr 30  2025 .0900\r\n".to_string(),
    );
    let mut add = |queue: &str, rows: &[(&str, String)]| {
        let mut list = String::new();
        for (id, nsml) in rows {
            let slug = format!("稿{}", &id[id.len() - 2..]);
            list.push_str(&list_line(false, id, &slug));
            stories.insert(format!("{id} {slug}"), nsml.clone());
        }
        queues.insert(queue.to_string(), list);
    };
    add(
        "51新聞台.SHOWS.0800.ONAIR",
        &[
            ("0000000A:00000001:00000A01", story("", "大片頭", 60, "＠28500", "")),
            ("0000000A:00000002:00000A02", story("A1", "合成早安稿0800", 120, "", "SOT")),
            ("0000000A:00000003:00000A03", story("A2", "合成直進", 0, "", "直進")),
            ("0000000A:00000004:00000A04", story("A3", "合成直進後一0800", 60, "", "SOT")),
            ("0000000A:00000005:00000A05", story("A4", "合成直進後二0800", 60, "", "SOT")),
        ],
    );
    add(
        "51新聞台.SHOWS.0900.ONAIR",
        &[
            ("0000000B:00000001:00000B01", story("", "大片頭", 60, "＠32100", "")),
            ("0000000B:00000002:00000B02", story("A1", "合成九點稿0900", 120, "", "SOT")),
        ],
    );
    FakeServer::start(queues, stories, None)
}

#[test]
fn stories_after_an_open_live_wait_and_the_hold_is_logged() {
    let server = live_show();
    let mut state = InewsState::default();
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 5 * 60, FetchMode::Manual).unwrap();
    assert_eq!(names_of(&r), ["大片頭.txt", "合成早安稿0800.txt", "合成直進.txt"]);
    assert!(r.log_line.contains("直進暫緩：07:58:00 合成直進 起，後續 2 則等待新硬時間"), "{}", r.log_line);

    // 30 分鐘後仍沒有新的硬時間：恢復一般判定，並留下警告。
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 28 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.files.len(), 5);
    assert!(r.meta.warnings.iter().any(|w| w.contains("直進暫緩逾 30 分鐘")), "{:?}", r.meta.warnings);

    // 關掉就是 v0.3.1 的行為。
    let mut off = cfg(server.port);
    off.hold_after_open_live = false;
    let r = state.fetch(&off, &creds("secret"), 8 * 3600 + 5 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.files.len(), 5);
}

#[test]
fn login_sends_the_verified_sequence_without_bom_or_longnames() {
    let server = two_shows(None);
    let msg = test_connection(&cfg(server.port), &creds("secret")).unwrap();
    assert!(msg.contains("登入成功"), "{msg}");
    assert!(msg.contains("2 個節次"), "{msg}");
    let cmds = server.commands();
    assert_eq!(&cmds[..4], ["USER tester", "PASS secret", "TYPE A", "SITE FORMAT=3NSML"]);
    assert!(!cmds.iter().any(|c| c.contains("LONGNAMES")));
    assert!(crate::lock_or_recover(&server.log).iter().all(|l| !l.starts_with(&[0xEF, 0xBB, 0xBF]) && l.ends_with(b"\r\n")));
    assert!(cmds.contains(&"CWD 51新聞台.SHOWS".to_string()));
}

#[test]
fn a_wrong_password_reports_a_login_failure_without_the_password() {
    let server = two_shows(None);
    let err = test_connection(&cfg(server.port), &creds("wrong")).unwrap_err();
    assert!(err.contains("登入失敗"), "{err}");
    assert!(err.contains("530"), "{err}");
    assert!(!err.contains("wrong"), "password leaked into {err}");
}

fn names_of(r: &FetchResult) -> Vec<&str> {
    r.files.iter().map(|(n, _)| n.as_str()).collect()
}

#[test]
fn a_round_imports_aired_rows_inside_the_time_window() {
    let server = two_shows(None);
    let mut state = InewsState::default();
    // 08:20：大片頭 07:55、早安稿 07:56、第二則 07:58、預告 07:59:30 都播過了。
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 20 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.meta.show, "0800");
    assert!(!r.meta.switched_early);
    assert_eq!((r.meta.range_start.as_str(), r.meta.range_end.as_str()), ("07:55:00", "08:55:00"));
    assert_eq!(r.meta.start_source, "硬時間");
    assert_eq!(r.meta.end_show.as_deref(), Some("0900"));
    assert_eq!(r.meta.cutoff_rule, "none", "marker cutoff is off by default");
    // float 的框不輸出；=CM 3==（08:50）還沒播到。
    assert_eq!(names_of(&r), ["大片頭.txt", "合成早安稿0800.txt", "合成第二則0800.txt", "下節預告三.txt"]);
    assert_eq!(r.meta.pending, 1);
    let early = &r.files[1].1;
    assert!(early.contains("\r\n累積時間: 07:56:00\r\n"), "computed cume filled in");
    assert_eq!(r.meta.stories[1].key, "0000000A:00000002");
    assert_eq!(r.meta.stories[1].version, "00000A02");
    assert_eq!(r.meta.stories[1].show, "0800");
    assert!(r.log_line.contains("範圍 07:55:00（硬時間）～ 08:55:00（0900 硬時間）"), "{}", r.log_line);
    assert!(r.log_line.contains("最後納入 07:59:30 下節預告三"), "{}", r.log_line);
    assert!(r.log_line.contains("第一則排除 08:50:00 =CM 3=="), "{}", r.log_line);
    // 時間校正只拿已播出的列：還沒播到的 =CM 3== 不在裡面（v0.3.9）。
    let rows: Vec<(&str, &str)> = r.meta.time_rows.iter().map(|t| (t.slug.as_str(), t.time.as_str())).collect();
    assert_eq!(rows, [("大片頭", "07:55:00"), ("合成早安稿0800", "07:56:00"), ("合成第二則0800", "07:58:00"), ("下節預告三", "07:59:30")]);
    assert_eq!((r.meta.time_rows[0].start, r.meta.time_rows[0].end), (28500, 32100), "07:55:00 ～ 08:55:00");
    // 0800 全部 7 則 + 為了算 0800 的結束時間讀的 0900 的 2 則。
    assert_eq!(*crate::lock_or_recover(&server.retrs), 9);

    // 第二輪：每個 queue LIST 一次，沒有任何變動就不 RETR。
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 21 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.meta.retrieved, 0);
    assert_eq!(*crate::lock_or_recover(&server.retrs), 9);
    let lists = server.commands().iter().filter(|c| *c == "LIST").count();
    assert_eq!(lists, 5, "root once (cached), both queues once per round");
}

#[test]
fn evening_fallback_reads_one_show_with_the_same_air_times_as_the_records() {
    // 晚報第二條路（v0.3.50）：沒有本地紀錄時直接讀那一節，時間要跟自動刷新算的一樣。
    let server = two_shows(None);
    let mut state = InewsState::default();
    let rows = state.read_show_with_air_times(&cfg(server.port), &creds("secret"), "0800").unwrap();
    let got: Vec<(&str, &str)> = rows.iter().map(|(t, _, s)| (s.title(), t.as_str())).collect();
    assert!(got.contains(&("合成早安稿0800", "07:56:00")), "{got:?}");
    assert!(got.contains(&("合成第二則0800", "07:58:00")), "{got:?}");
    let (_, secs, _) = rows.iter().find(|(_, _, s)| s.title() == "合成早安稿0800").unwrap();
    assert_eq!(*secs, 7 * 3600 + 56 * 60);
    let window: Vec<&str> = rows
        .iter()
        .filter(|(t, _, _)| news_script_core::search::air_time_in_window(t, "07:56", "07:58"))
        .map(|(_, _, s)| s.title())
        .collect();
    assert_eq!(window, ["合成早安稿0800", "合成第二則0800"], "the floated 合成框 never aired");
}

#[test]
fn the_next_show_takes_over_once_its_first_hard_time_passes() {
    let server = two_shows(None);
    let mut state = InewsState::default();
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 54 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.meta.show, "0800");
    // 08:55:30：0900 的大片頭（08:55:00）已經開始，九點稿（08:56:00）還沒。
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 55 * 60 + 30, FetchMode::Manual).unwrap();
    assert_eq!(r.meta.show, "0900");
    assert!(r.meta.switched_early);
    assert_eq!(r.meta.show_label, "09");
    assert_eq!(names_of(&r), ["大片頭.txt"]);
    assert_eq!(r.meta.switched_from, None, "manual imports never do the final sync");
}

#[test]
fn switching_shows_does_a_final_sync_of_the_old_one_then_sweeps_it_ten_minutes_later() {
    let server = two_shows(None);
    let mut state = InewsState::default();
    let mut c = cfg(server.port);
    // 這個測試的時間軸照「換節後 10 分鐘」寫（預設 11/21 起改成 5 分鐘，這裡明確設回 10）。
    c.sweep_delay_minutes = 10;
    let auto = |start| FetchMode::Auto { session_start: start };
    // 08:51 開始自動刷新：0800，=CM 3==（08:50）剛播。
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 51 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.show, "0800");
    assert_eq!(r.meta.closed_show, None, "never sweeps a show that ended before auto-refresh started");
    // 08:55:30 換到 0900：先對 0800 做最後一次同步（累積時間 < 08:55:00），預備稿不納入。
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 55 * 60 + 30, auto(false)).unwrap();
    assert_eq!(r.meta.show, "0900");
    assert_eq!(r.meta.switched_from.as_deref(), Some("0800"));
    let shows: Vec<(&str, &str)> = r.meta.stories.iter().map(|s| (s.show.as_str(), s.file_name.as_str())).collect();
    assert_eq!(
        shows,
        [
            ("0800", "大片頭.txt"),
            ("0800", "合成早安稿0800.txt"),
            ("0800", "合成第二則0800.txt"),
            ("0800", "下節預告三.txt"),
            ("0800", "=CM 3==.txt"),
            ("0900", "大片頭_2.txt"),
        ]
    );
    assert!(r.log_line.contains("換節 0800 → 0900"), "{}", r.log_line);
    // 09:04 還沒到補掃時間（0900 在 08:55 換節，換節後 10 分鐘 = 09:05）。
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 4 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    assert!(r.meta.stories.iter().all(|s| s.show == "0900"));
    // 0800 還沒補掃完：它已播出的列照樣校正時間。
    assert!(r.meta.time_rows.iter().any(|t| t.show == "0800" && t.slug == "合成早安稿0800"));
    assert!(r.meta.time_rows.iter().any(|t| t.show == "0900"));
    // 09:05 補掃 0800：不看現在時間，累積時間 < 08:55:00 的全部納入；分隔線可以寫了。
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 5 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("0800"));
    let swept: Vec<&str> = r.meta.stories.iter().filter(|s| s.show == "0800").map(|s| s.file_name.as_str()).collect();
    assert_eq!(swept.len(), 5);
    assert!(!r.files.iter().any(|(_, t)| t.contains("合成預備稿0800")));
    assert!(r.log_line.contains("補掃 0800"), "{}", r.log_line);
    assert!(r.meta.time_rows.iter().any(|t| t.show == "0800"), "the sweep round still corrects 0800");
    // 只補掃一次。補掃完之後 0800 就不再校正。
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 11 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    assert!(r.meta.time_rows.iter().all(|t| t.show == "0900"));
}

#[test]
fn a_restart_across_a_show_switch_resumes_the_old_shows_final_sync_and_sweep() {
    // 08:51 在跟 0800，存檔後程式停了；08:56 重開時已經是 0900（v0.3.5）。
    let server = two_shows(None);
    let c = cfg(server.port);
    let auto = |start| FetchMode::Auto { session_start: start };
    let mut state = InewsState::default();
    state.fetch(&c, &creds("secret"), 8 * 3600 + 51 * 60, auto(true)).unwrap();
    let saved = state.saved("1029");
    assert_eq!(saved.last_show.as_deref(), Some("0800"));

    // 重開＝session_start：記憶體裡的狀態作廢，只剩存檔。
    state.set_resume(Some(saved));
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 56 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.show, "0900");
    assert_eq!(r.meta.resumed_show.as_deref(), Some("0800"));
    assert_eq!(r.meta.switched_from.as_deref(), Some("0800"));
    assert!(r.log_line.contains("補做 0800 的收尾"), "{}", r.log_line);
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 5 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("0800"));
}

#[test]
fn a_restart_without_a_saved_show_still_never_sweeps_backwards() {
    let server = two_shows(None);
    let c = cfg(server.port);
    let auto = |start| FetchMode::Auto { session_start: start };
    let mut state = InewsState::default();
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 56 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.resumed_show, None);
    assert_eq!(r.meta.switched_from, None);
    let r = state.fetch(&c, &creds("secret"), 9 * 3600 + 5 * 60, auto(false)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    // 存檔的節次離現在太遠（中間有節次沒跟到）：不補，只記下來。
    state.set_resume(Some(SavedSession {
        day: "1029".into(),
        last_show: Some("0700".into()),
        swept_for: None,
        ..Default::default()
    }));
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 56 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.switched_from, None);
    assert!(r.log_line.contains("上次停在 0700"), "{}", r.log_line);
}

fn slugs(s: &ShowSnapshot) -> Vec<&str> {
    s.stories.iter().map(|r| r.slug.as_str()).collect()
}

#[test]
fn the_rundown_snapshot_keeps_every_story_of_the_show_except_commercials() {
    let server = two_shows(None);
    let mut state = InewsState::default();
    // 08:20：預備稿（累積時間 ≥ 下一節開始）和 float 的框沒被匯入，但 JSON 要有；=CM 3== 不要。
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 20 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.rundown.len(), 1, "0800's wrap-around previous show (0900, yesterday's) is not today's data");
    let s = &r.rundown[0];
    assert_eq!((s.show.as_str(), s.nominal), ("0800", 28800));
    assert_eq!(slugs(s), ["大片頭", "合成早安稿0800", "合成框", "合成第二則0800", "下節預告三", "合成預備稿0800"]);
    let early = &s.stories[1];
    assert_eq!((early.style.as_str(), early.id.as_str()), ("SOT", "0000000A:00000002"));
    assert_eq!(early.bars, ["合成早安稿0800標題"]);
    assert_eq!(r.files.len(), 4, "the collab doc input is unchanged");
}

#[test]
fn the_rundown_snapshot_has_the_old_show_at_a_switch_and_after_a_restart() {
    let server = two_shows(None);
    let c = cfg(server.port);
    let auto = |start| FetchMode::Auto { session_start: start };
    let mut state = InewsState::default();
    state.fetch(&c, &creds("secret"), 8 * 3600 + 51 * 60, auto(true)).unwrap();
    // 換節那一輪：新舊兩節都在。
    let r = state.fetch(&c, &creds("secret"), 8 * 3600 + 55 * 60 + 30, auto(false)).unwrap();
    let shows: Vec<&str> = r.rundown.iter().map(|s| s.show.as_str()).collect();
    assert_eq!(shows, ["0800", "0900"]);
    assert!(slugs(&r.rundown[0]).contains(&"合成預備稿0800"));

    // 重開時沒有存檔：不會對 0800 做最後同步或補掃，但 JSON 還是帶著它。假伺服器一次只
    // 服務一條連線，舊的狀態要先放掉。
    state.drop_session();
    let mut fresh = InewsState::default();
    let r = fresh.fetch(&c, &creds("secret"), 8 * 3600 + 56 * 60, auto(true)).unwrap();
    assert_eq!(r.meta.switched_from, None);
    assert_eq!(r.meta.closed_show, None);
    assert!(r.files.iter().all(|(_, t)| !t.contains("合成預備稿0800")));
    let shows: Vec<&str> = r.rundown.iter().map(|s| s.show.as_str()).collect();
    assert_eq!(shows, ["0800", "0900"]);
    assert!(slugs(&r.rundown[0]).contains(&"合成預備稿0800"));
}

#[test]
fn a_show_belongs_to_the_broadcast_day_it_airs_in() {
    let d = |m, day| chrono::NaiveDate::from_ymd_opt(2026, m, day).unwrap();
    // 08:55 看 2400（00:00）：明天凌晨，但還在今天的播出日裡。
    assert_eq!(show_broadcast_date(at(27, 23, 55), "02:00", 0), d(10, 27));
    // 00:30 的 2400 屬於前一天；02:05 看 0100 也是前一天，看 0200 以後的節次才是當天。
    assert_eq!(show_broadcast_date(at(27, 0, 30), "02:00", 0), d(10, 26));
    assert_eq!(show_broadcast_date(at(27, 2, 5), "02:00", 3600), d(10, 26));
    assert_eq!(show_broadcast_date(at(27, 2, 5), "02:00", 6 * 3600), d(10, 27));
    // 00:05 還在補掃 2300：23:00 是前一個日曆日。
    assert_eq!(show_broadcast_date(at(27, 0, 5), "02:00", 23 * 3600), d(10, 26));
    assert_eq!(show_broadcast_date(at(27, 10, 0), "02:00", 9 * 3600), d(10, 27));
    // 設定壞掉就當 00:00。
    assert_eq!(show_broadcast_date(at(27, 1, 30), "兩點", 3600), d(10, 27));
}

fn snapshot(show: &str, nominal: u32, rows: &[(&str, &str)]) -> ShowSnapshot {
    let stories = rows.iter().map(|(slug, updated)| RundownStory { slug: slug.to_string(), updated: updated.to_string(), ..Default::default() });
    ShowSnapshot { show: show.into(), nominal, stories: stories.collect() }
}

#[test]
fn rundown_files_merge_each_round_and_old_ones_are_pruned_after_thirty_days() {
    let dir = std::env::temp_dir().join(format!("nst-rundown-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for d in ["20260926", "20260927", "20261001"] {
        std::fs::write(dir.join(format!("{d}.json")), "{}").unwrap();
    }
    std::fs::write(dir.join("notes.json"), "x").unwrap();

    let now = at(27, 10, 5);
    write_rundown(&dir, now, "02:00", vec![snapshot("1000", 36000, &[("甲", "a"), ("乙", "a")])]).unwrap();
    write_rundown(&dir, now, "02:00", vec![snapshot("0900", 32400, &[("丙", "a")]), snapshot("1000", 36000, &[("乙", "b")])]).unwrap();

    let day = RundownDay::from_json(&std::fs::read_to_string(dir.join("20261027.json")).unwrap()).unwrap();
    assert_eq!(day.date, "2026-10-27");
    let one = |show: &str| day.shows[show].iter().map(|s| (s.slug.as_str(), s.version)).collect::<Vec<_>>();
    assert_eq!(one("1000"), [("甲", 1), ("乙", 2)], "unseen stories stay, a changed one counts a version");
    assert_eq!(one("0900"), [("丙", 1)]);
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    left.sort();
    assert_eq!(left, ["20261001.json", "20261027.json", "notes.json"], "no temp file left, 30+ day old files pruned");

    // 壞掉的檔案不會連同新資料一起被蓋掉。
    std::fs::write(dir.join("20261027.json"), "{ broken").unwrap();
    write_rundown(&dir, now, "02:00", vec![snapshot("1000", 36000, &[("丁", "a")])]).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("20261027.json.bad")).unwrap(), "{ broken");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_search_store_keeps_air_time_and_story_text_apart_from_the_clip_file() {
    let dir = std::env::temp_dir().join(format!("nst-search-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let now = chrono::NaiveDate::from_ymd_opt(2026, 11, 11).unwrap().and_hms_opt(9, 30, 0).unwrap();
    let row = |air: &str, raw: Option<&str>| SearchRow {
        entry: SearchEntry {
            slug: "合成稿0900".into(),
            id: "0000ABCD:00001234".into(),
            version: "00005678".into(),
            style: "SOT".into(),
            air_time: air.into(),
            updated: "2026-11-11 09:00:00".into(),
        },
        raw: raw.map(str::to_string),
    };
    let show = |r| vec![SearchShow { show: "0900".into(), nominal: 9 * 3600, stories: vec![r] }];
    write_search(&dir, now, "02:00", show(row("09:12:58", Some("<nsml>原文</nsml>")))).unwrap();
    // 下一輪：時間挪了、這一輪快取裡沒有原文。原文檔不會被刪、時間更新。
    write_search(&dir, now, "02:00", show(row("09:13:30", None))).unwrap();
    let day = SearchDay::from_json(&std::fs::read_to_string(dir.join("20261111").join("index.json")).unwrap()).unwrap();
    assert_eq!(day.shows["0900"].len(), 1);
    assert_eq!(day.shows["0900"][0].air_time, "09:13:30");
    let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 11).unwrap();
    assert_eq!(read_search_story(&dir, date, "0000ABCD:00001234", "00005678").as_deref(), Some("<nsml>原文</nsml>"));
    assert_eq!(read_search_story(&dir, date, "0000ABCD:00001234", "OTHER"), None, "別的版本沒存就是沒有");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn old_logs_are_pruned_after_fourteen_days() {
    let dir = std::env::temp_dir().join(format!("nst-log-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for d in ["20261001", "20261011", "20261012", "20261025"] {
        std::fs::write(dir.join(format!("inews-{d}.log")), "x").unwrap();
    }
    std::fs::write(dir.join("anomaly-20261010-124520.json"), "x").unwrap();
    std::fs::write(dir.join("anomaly-20261024-124520.json"), "x").unwrap();
    std::fs::write(dir.join("other.txt"), "x").unwrap();
    prune_logs(&dir, "20261025");
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    left.sort();
    assert_eq!(left, ["anomaly-20261024-124520.json", "inews-20261012.log", "inews-20261025.log", "other.txt"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_dropped_connection_is_reconnected_transparently() {
    // 第 8 個指令（進 queue 的 CWD）時伺服器直接斷線，像閒置被踢掉一樣。
    let server = two_shows(Some(8));
    let mut state = InewsState::default();
    let r = state.fetch(&cfg(server.port), &creds("secret"), 8 * 3600 + 20 * 60, FetchMode::Manual).unwrap();
    assert_eq!(r.meta.show, "0800");
    let logins = server.commands().iter().filter(|c| c.starts_with("USER")).count();
    assert!(logins >= 2, "reconnected and logged in again");
}

#[test]
fn an_empty_queue_answering_550_is_an_empty_rundown() {
    let mut queues = HashMap::new();
    queues.insert("51新聞台.SHOWS".to_string(), "d--------- 1 d 27 Apr 30  2025 .0800\r\n".to_string());
    queues.insert("51新聞台.SHOWS.0800.ONAIR".to_string(), String::new());
    let server = FakeServer::start(queues, HashMap::new(), None);
    let r = InewsState::default().fetch(&cfg(server.port), &creds("secret"), 8 * 3600, FetchMode::Manual).unwrap();
    assert!(r.files.is_empty());
    assert_eq!(r.meta.list_count, 0);
}

fn at(d: u32, h: u32, m: u32) -> chrono::NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(2026, 10, d).unwrap().and_hms_opt(h, m, 0).unwrap()
}

#[test]
fn stories_aired_before_two_belong_to_the_previous_day() {
    assert_eq!(broadcast_days(at(27, 1, 30), "02:00"), ("1026".into(), "1025".into()));
    assert_eq!(broadcast_days(at(27, 0, 5), "02:00"), ("1026".into(), "1025".into()));
    assert_eq!(broadcast_days(at(27, 2, 10), "02:00"), ("1027".into(), "1026".into()));
    assert_eq!(broadcast_days(at(26, 23, 59), "02:00"), ("1026".into(), "1025".into()));
    // Month and year boundaries.
    let jan1 = chrono::NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(1, 0, 0).unwrap();
    assert_eq!(broadcast_days(jan1, "02:00"), ("1231".into(), "1230".into()));
    // A broken setting reads as midnight rather than failing the compare.
    assert_eq!(broadcast_days(at(27, 1, 30), "兩點"), ("1027".into(), "1026".into()));
}

// --- rundown 異常保護的模擬（v0.3.11）--------------------------------------------

const SIM_KEYS: [&str; 9] = ["A", "B", "C", "D", "E", "M1", "M2", "M3", "F"];

/// 一節的模擬 rundown：片頭（硬時間 `hard`）後面照 `order` 排。每則稿的 ID 固定，
/// 搬動不會變。M 開頭的長 2 分鐘，其他 5 分鐘。
fn sim_rows(show: &str, hard: u32, order: &[&str]) -> Vec<(String, String, String)> {
    let mut v = vec![(format!("{show}0000:00000000:00000001"), "片頭".to_string(), story("", "片頭", 60, &format!("＠{hard}"), ""))];
    for k in order {
        let n = SIM_KEYS.iter().position(|x| x == k).map_or(0x50 + k.len(), |i| i + 1);
        let len = if k.starts_with('M') { 120 } else { 300 };
        let title = format!("{k}模擬稿{show}");
        v.push((format!("{show}0000:{n:08X}:00000001"), format!("稿{k}"), story("A1", &title, len, "", "SOT")));
    }
    v
}

fn sim_server(shows: &[&str]) -> FakeServer {
    let mut queues = HashMap::new();
    let root: String = shows.iter().map(|s| format!("d--------- 1 d    27 Apr 30  2025 .{s}\r\n")).collect();
    queues.insert("51新聞台.SHOWS".to_string(), root);
    FakeServer::start(queues, HashMap::new(), None)
}

fn hold_of(r: &FetchResult, k: &str) -> Option<Option<Hold>> {
    r.meta.stories.iter().find(|s| s.file_name.starts_with(&format!("{k}模擬稿"))).map(|s| s.hold)
}

fn hm(h: u32, m: u32) -> u32 {
    h * 3600 + m * 60
}

const NORMAL: [&str; 9] = ["A", "B", "C", "D", "E", "M1", "M2", "M3", "F"];
/// 製作人把播過的 A～D 拖到最後面，還沒重設硬時間：E、M1～M3、F 往前縮到 11:41～11:52。
const MOVED: [&str; 9] = ["E", "M1", "M2", "M3", "F", "A", "B", "C", "D"];
const Q1200: &str = "51新聞台.SHOWS.1200.ONAIR";
const Q1400: &str = "51新聞台.SHOWS.1400.ONAIR";

#[test]
fn sim_a_mass_move_is_held_until_the_rundown_settles_then_written_normally() {
    let server = sim_server(&["1200", "1400"]);
    server.set_queue(Q1200, &sim_rows("1200", 42000, &NORMAL));
    server.set_queue(Q1400, &sim_rows("1400", 50100, &["A"]));
    let c = cfg(server.port);
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    // 12:04 剛打開：A～E 已播出，第一輪都等確認；12:05 確認，可以寫。
    let r = st.fetch(&c, &pw, hm(12, 4), auto(true)).unwrap();
    assert_eq!(hold_of(&r, "E"), Some(Some(Hold::Confirm)));
    let r = st.fetch(&c, &pw, hm(12, 5), auto(false)).unwrap();
    assert_eq!(hold_of(&r, "E"), Some(None));
    assert!(!r.meta.cooling && r.extra_logs.is_empty(), "{:?}", r.extra_logs);

    // 12:06 大量搬移：還沒播的 M1～M3、F 被算成 11:46～11:52 已播出。
    server.set_queue(Q1200, &sim_rows("1200", 42000, &MOVED));
    let r = st.fetch(&c, &pw, hm(12, 6), auto(false)).unwrap();
    assert!(r.meta.cooling);
    for k in ["M1", "M2", "M3", "F"] {
        assert_eq!(hold_of(&r, k), Some(Some(Hold::Suspect)), "{k}");
    }
    assert_eq!(hold_of(&r, "A"), Some(Some(Hold::Cooldown)));
    assert!(r.meta.time_rows.iter().all(|t| t.show != "1200"), "no time correction while cooling");
    assert!(r.extra_logs.iter().any(|l| l.starts_with("[異常] 1200") && l.contains("4 則新播出的稿")), "{:?}", r.extra_logs);
    assert_eq!(r.extra_logs.iter().filter(|l| l.starts_with("[可疑] 1200")).count(), 4);
    let dump = r.anomaly_dump.as_deref().expect("anomaly dump");
    assert!(dump.contains("M1模擬稿1200") && dump.contains("\"previous\""), "{dump}");
    assert!(r.meta.warnings.iter().any(|w| w.contains("可疑稿 4 則不寫入")), "{:?}", r.meta.warnings);

    // 12:07 還在搬（同一個錯的樣子）：冷卻中，可疑稿照樣擋。
    let r = st.fetch(&c, &pw, hm(12, 7), auto(false)).unwrap();
    assert!(r.meta.cooling);
    assert_eq!(hold_of(&r, "M1"), Some(Some(Hold::Suspect)));

    // 12:08 製作人搬回去：時間整段跳回來，這一輪也算異常；M1、M2 真的播到了，不再可疑。
    server.set_queue(Q1200, &sim_rows("1200", 42000, &NORMAL));
    let r = st.fetch(&c, &pw, hm(12, 8), auto(false)).unwrap();
    assert!(r.meta.cooling);
    assert_eq!(hold_of(&r, "M1"), Some(Some(Hold::Cooldown)));
    assert_eq!(hold_of(&r, "M2"), Some(Some(Hold::Cooldown)));
    assert_eq!(hold_of(&r, "M3"), None, "M3 (12:10) has not aired yet");
    assert!(!r.meta.warnings.iter().any(|w| w.contains("可疑稿")), "{:?}", r.meta.warnings);

    // 12:09 第 1 輪穩定：仍在冷卻中。
    assert!(st.fetch(&c, &pw, hm(12, 9), auto(false)).unwrap().meta.cooling, "12:09");
    // 12:10 連續 2 輪穩定（v19 預設）：恢復，M1、M2 可以寫；M3 剛在 12:10 播出，等 12:11 確認。
    let r = st.fetch(&c, &pw, hm(12, 10), auto(false)).unwrap();
    assert!(!r.meta.cooling);
    assert!(r.extra_logs.iter().any(|l| l.contains("[異常解除] 1200 連續 2 輪穩定")), "{:?}", r.extra_logs);
    for k in ["A", "E", "M1", "M2"] {
        assert_eq!(hold_of(&r, k), Some(None), "{k}");
    }
    assert_eq!(hold_of(&r, "M3"), Some(Some(Hold::Confirm)), "M3");
    assert!(r.meta.time_rows.iter().any(|t| t.show == "1200"), "time correction is back");
    let r = st.fetch(&c, &pw, hm(12, 11), auto(false)).unwrap();
    assert_eq!(hold_of(&r, "M3"), Some(None), "M3 confirmed");
    // F 12:12 播出：一般流程，等一輪確認。
    let r = st.fetch(&c, &pw, hm(12, 12), auto(false)).unwrap();
    assert_eq!(hold_of(&r, "F"), Some(Some(Hold::Confirm)));
    let r = st.fetch(&c, &pw, hm(12, 13), auto(false)).unwrap();
    assert_eq!(hold_of(&r, "F"), Some(None));
}

#[test]
fn sim_a_move_that_is_never_fixed_keeps_the_stories_out_through_the_sweep() {
    let server = sim_server(&["1200", "1400"]);
    server.set_queue(Q1200, &sim_rows("1200", 42000, &NORMAL));
    server.set_queue(Q1400, &sim_rows("1400", 50100, &["A"]));
    let c = cfg(server.port);
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");
    st.fetch(&c, &pw, hm(12, 4), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(12, 5), auto(false)).unwrap();
    server.set_queue(Q1200, &sim_rows("1200", 42000, &MOVED));
    st.fetch(&c, &pw, hm(12, 6), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(12, 7), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(12, 8), auto(false)).unwrap();
    // 錯的時間一直留著：3 輪穩定後冷卻結束，但可疑稿不放行。
    let r = st.fetch(&c, &pw, hm(12, 9), auto(false)).unwrap();
    assert!(!r.meta.cooling);
    assert_eq!(hold_of(&r, "A"), Some(None));
    for k in ["M1", "M2", "M3", "F"] {
        assert_eq!(hold_of(&r, k), Some(Some(Hold::Suspect)), "{k}");
    }
    // 可疑稿也不拿去校正已經寫進文件的行。
    assert!(!r.meta.time_rows.iter().any(|t| t.slug.starts_with("M1")));

    // 13:56 換到 1400：1200 最後同步；14:06 補掃 1200。可疑稿兩次都擋。
    let r = st.fetch(&c, &pw, hm(13, 56), auto(false)).unwrap();
    assert_eq!(r.meta.switched_from.as_deref(), Some("1200"));
    let m1 = r.meta.stories.iter().find(|s| s.file_name.starts_with("M1模擬稿1200")).unwrap();
    assert_eq!((m1.show.as_str(), m1.hold), ("1200", Some(Hold::Suspect)));
    let r = st.fetch(&c, &pw, hm(14, 6), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1200"));
    let swept: Vec<_> = r.meta.stories.iter().filter(|s| s.show == "1200").collect();
    assert!(swept
        .iter()
        .filter(|s| s.file_name.starts_with('M') || s.file_name.starts_with('F'))
        .all(|s| s.hold == Some(Hold::Suspect)));
    assert!(swept.iter().filter(|s| s.file_name.starts_with('E')).all(|s| s.hold.is_none()));
    assert!(r.meta.warnings.iter().any(|w| w.contains("可疑稿 4 則不寫入")), "{:?}", r.meta.warnings);
}

#[test]
fn sim_a_story_that_shows_up_after_the_sweep_is_written_by_the_recheck() {
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    st.fetch(&c, &pw, hm(11, 0), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(11, 1), auto(false)).unwrap();
    // 11:56 換節（上一節還沒補掃，不在複查範圍），11:57 第二輪：沒有要複查的。
    st.fetch(&c, &pw, hm(11, 56), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(11, 57), auto(false)).unwrap();
    assert!(r.extra_logs.iter().any(|l| l.contains("[複查] （沒有要複查的節次）")), "{:?}", r.extra_logs);
    let r = st.fetch(&c, &pw, hm(12, 6), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1100"));

    // 補掃之後，1100 才多出一則 X（11:11 播出）。
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C", "X"]));
    let r = st.fetch(&c, &pw, hm(12, 26), auto(false)).unwrap();
    assert!(hold_of(&r, "X").is_none(), "not due yet");
    let r = st.fetch(&c, &pw, hm(12, 27), auto(false)).unwrap();
    let x = r.meta.stories.iter().find(|s| s.file_name.starts_with("X模擬稿1100")).expect("X picked");
    assert_eq!((x.recheck, x.hold, x.show.as_str()), (true, Some(Hold::Confirm), "1100"));
    assert!(!r.meta.stories.iter().any(|s| s.recheck && !s.file_name.starts_with('X')), "already handled stories are not offered again");
    assert!(r.meta.time_rows.iter().any(|t| t.show == "1100"), "the recheck also corrects times");
    let r = st.fetch(&c, &pw, hm(12, 28), auto(false)).unwrap();
    let x = r.meta.stories.iter().find(|s| s.file_name.starts_with("X模擬稿1100")).expect("X picked");
    assert_eq!((x.recheck, x.hold), (true, None));
    assert!(
        r.extra_logs.iter().any(|l| l == "[複查] 1100：補掃後才出現的已播出稿 1 則（X模擬稿1100），寫在文件最下面"),
        "{:?}",
        r.extra_logs
    );
    let meta = r.meta.recheck.as_ref().expect("recheck meta");
    assert_eq!(meta.shows, ["1100", "1200"]);
    assert!(meta.aired_keys.contains(&x.key));
    let r = st.fetch(&c, &pw, hm(12, 29), auto(false)).unwrap();
    assert!(hold_of(&r, "X").is_none() && r.meta.recheck.is_none());
}

#[test]
fn sim_the_recheck_ignores_re_saved_stories_and_non_story_rows() {
    // v0.3.35，11/19：製作人播完再整理 1100，每一列存檔後 story key 都換了，複查把
    // `=====CM1=======`、`主編：…` 這些列當成漏寫的稿撿回來，還寫進一則空白稿。
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");
    st.fetch(&c, &pw, hm(11, 0), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(11, 1), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 56), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 57), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(12, 6), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1100"));

    // 補掃之後：A～C 被存檔（key 中段換掉），中間多了沒有樣式的 CM 列、主編列和空白列。
    let mut rows: Vec<(String, String, String)> = sim_rows("1100", 39300, &["A", "B", "C"])
        .into_iter()
        .map(|(name, file, xml)| (name.replacen(":0000000", ":00A0000", 1), file, xml))
        .collect();
    rows.insert(2, ("1100CM00:000000F1:00000001".into(), "CM1".into(), story("", "=====CM1=======", 120, "", "")));
    rows.insert(3, ("1100ED00:000000F2:00000001".into(), "主編".into(), story("", "主編：合成", 0, "", "")));
    rows.insert(4, ("1100BL00:000000F3:00000001".into(), "空白".into(), story("", "", 30, "", "SOT")));
    server.set_queue(q1100, &rows);
    st.fetch(&c, &pw, hm(12, 26), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(12, 27), auto(false)).unwrap();
    assert!(!r.meta.stories.iter().any(|s| s.recheck), "{:?}", r.meta.stories.iter().map(|s| &s.file_name).collect::<Vec<_>>());
    let r = st.fetch(&c, &pw, hm(12, 28), auto(false)).unwrap();
    assert!(r.extra_logs.iter().any(|l| l.starts_with("[複查] 1100") && l.contains("0 則")), "{:?}", r.extra_logs);
    // 疑似誤寫改看節次＋slug：key 換了，slug 還在就不算。
    let meta = r.meta.recheck.as_ref().expect("recheck meta");
    assert!(meta.aired_slugs.contains(&"1100|A模擬稿1100".to_string()), "{:?}", meta.aired_slugs);
}

#[test]
fn window_end_unix_aligns_daytime_and_cross_midnight_shows() {
    use news_script_core::inews::{Slot, StartSource, Window};
    let slot = |show: &str, nominal: u32, start: i64| Slot {
        show: show.into(),
        nominal,
        start,
        source: StartSource::HardTime,
        off_air: false,
    };
    let unix_of = |d: u32, h: u32, m: u32| at(d, h, m).and_utc().timestamp() - 8 * 3600;

    // 日間：10/27 14:01 複查 1100（11:40 結束）→ 10/27 11:40:00+08:00。
    let w1100 = Window {
        slot: slot("1100", 11 * 3600, 10 * 3600 + 55 * 60),
        next: Some(slot("1200", 12 * 3600, 11 * 3600 + 40 * 60)),
    };
    assert_eq!(window_end_unix(at(27, 14, 1), "02:00", &w1100), unix_of(27, 11, 40));

    // 跨午夜（02:00 分界，10/28 01:30 仍屬 10/27 播出日）：
    // 2300（23:55 結束）→ 10/27 23:55；2400（00:55 結束）→ 10/28 00:55。
    let w2300 = Window {
        slot: slot("2300", 23 * 3600, 22 * 3600 + 55 * 60),
        next: Some(slot("2400", 0, -5 * 60)),
    };
    assert_eq!(window_end_unix(at(28, 1, 30), "02:00", &w2300), unix_of(27, 23, 55));

    let w2400 = Window {
        slot: slot("2400", 0, -5 * 60),
        next: Some(slot("0100", 3600, 55 * 60)),
    };
    assert_eq!(window_end_unix(at(28, 1, 30), "02:00", &w2400), unix_of(28, 0, 55));
}

#[test]
fn sim_recheck_skips_post_end_drafts_and_keeps_genuine_missed_story() {
    // 重現 12/21：1100 播完並補掃後，編輯在舊 1100 稿單插了事後新建／無序號改寫的草稿；
    // 複查應擋下這兩種草稿並記 `[複查略過]`，同時仍補寫真正漏抓的已播出稿。
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    st.fetch(&c, &pw, hm(11, 0), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(11, 1), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 56), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 57), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(12, 6), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1100"));

    // 1100 的結束時間對齊目前播出日的 11:55:00（1200 硬時間 42900s），避免凌晨跑測試錯日。
    let bdate = broadcast_date(taipei_now(), &c.broadcast_day_start);
    let end_1100_unix = (bdate.and_time(chrono::NaiveTime::MIN)
        + chrono::Duration::seconds(42900))
    .and_utc()
    .timestamp()
        - 8 * 3600;
    let dated = |page: &str, title: &str, style: &str, create: i64, modify: i64| {
        format!(
            "<nsml><fields><string id=\"page-number\">{page}</string><string id=\"title\">{title}</string>\
             <string id=\"v-style\">{style}</string><duration id=\"total-time\">25</duration>\
             <string id=\"cume-time\"></string><date id=\"create-date\">{create}</date>\
             <date id=\"modify-date\">{modify}</date></fields><body><p>{title}的合成內文。</p></body></nsml>"
        )
    };

    let mut rows = sim_rows("1100", 39300, &["A", "B", "C"]);
    // 1) 1100 結束後 2 小時才新建的無頁碼草稿（對應 12/21 事件）。
    rows.push((
        "1100DR01:000000A1:00000001".into(),
        "草稿1".into(),
        dated("", "合成新建草稿14", "sl", end_1100_unix + 7200, end_1100_unix + 8400),
    ));
    // 2) 舊稿被借進 1100、無序號且在節次結束後才修改。
    rows.push((
        "1100DR02:000000A2:00000001".into(),
        "草稿2".into(),
        dated("", "合成借稿草稿14", "sl", end_1100_unix - 5400, end_1100_unix + 3600),
    ));
    // 3) 真正播前建立、有序號的漏抓已播出稿。
    rows.push((
        "1100OK01:000000A3:00000001".into(),
        "真稿".into(),
        dated("*05", "合成漏抓真稿1100", "SOT", end_1100_unix - 3600, end_1100_unix - 600),
    ));
    server.set_queue(q1100, &rows);

    // pass 0（12:27）：只把真稿放進候選，兩則草稿連 Hold::Confirm 都不該進。
    let r = st.fetch(&c, &pw, hm(12, 27), auto(false)).unwrap();
    let rechecks: Vec<&str> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.recheck)
        .map(|s| s.file_name.as_str())
        .collect();
    assert_eq!(rechecks, ["合成漏抓真稿1100.txt"]);

    // pass 1（12:28）：只寫真稿，兩則草稿各記一筆 `[複查略過]`。
    let r = st.fetch(&c, &pw, hm(12, 28), auto(false)).unwrap();
    let rechecks: Vec<&str> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.recheck)
        .map(|s| s.file_name.as_str())
        .collect();
    assert_eq!(rechecks, ["合成漏抓真稿1100.txt"]);
    assert!(
        r.extra_logs.iter().any(|l| l.contains("[複查略過] 1100 合成新建草稿14：撰稿時間")),
        "{:?}",
        r.extra_logs
    );
    assert!(
        r.extra_logs.iter().any(|l| l.contains("[複查略過] 1100 合成借稿草稿14：無序號且修改時間")),
        "{:?}",
        r.extra_logs
    );
    assert!(
        r.extra_logs
            .iter()
            .any(|l| l == "[複查] 1100：補掃後才出現的已播出稿 1 則（合成漏抓真稿1100），寫在文件最下面"),
        "{:?}",
        r.extra_logs
    );
}

#[test]
fn p1_7a_same_round_sweep_and_recheck_does_not_reselect_previous_show() {
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    // 11:32 開始自動刷新（recheck 基準 11:32），11:56 換節到 1200。
    st.fetch(&c, &pw, hm(11, 32), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(11, 33), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 56), auto(false)).unwrap();
    // 12:02 同時滿補掃延遲（11:55 + 5 分）與 30 分鐘定時複查（11:32 + 30 分）。
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C", "X"]));
    let r = st.fetch(&c, &pw, hm(12, 2), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1100"));
    let x_offers: Vec<(Option<Hold>, bool)> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.file_name.starts_with("X模擬稿1100"))
        .map(|s| (s.hold, s.recheck))
        .collect();
    assert_eq!(
        x_offers,
        [(None, false)],
        "同輪補掃與複查不得撞車，X 只能由補掃送出一次且非 recheck"
    );
}

#[test]
fn p1_7b_recheck_confirms_resaved_story_by_show_and_slug_while_blocking_suspects() {
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C", "D", "E", "M1"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let mut st = InewsState::default();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    // 11:20 正常跟進 A~D，接著把 A~D 拖到最後面讓 M1 變成可疑稿。
    st.fetch(&c, &pw, hm(11, 18), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(11, 19), auto(false)).unwrap();
    server.set_queue(q1100, &sim_rows("1100", 39300, &["E", "M1", "A", "B", "C", "D"]));
    let r = st.fetch(&c, &pw, hm(11, 20), auto(false)).unwrap();
    assert_eq!(hold_of(&r, "M1"), Some(Some(Hold::Suspect)), "前提：M1 必須先成為可疑稿");

    st.fetch(&c, &pw, hm(11, 21), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 56), auto(false)).unwrap();
    st.fetch(&c, &pw, hm(11, 57), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(12, 1), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("1100"));

    // 補掃後 1100 多出 X（一般晚到稿），同時 M1 仍在錯位；先跑 Pass 0（12:27）。
    let mut rows_p0 = sim_rows("1100", 39300, &["E", "M1", "A", "B", "C", "D", "X"]);
    server.set_queue(q1100, &rows_p0);
    let r = st.fetch(&c, &pw, hm(12, 27), auto(false)).unwrap();
    let x_p0: Vec<(Option<Hold>, bool)> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.file_name.starts_with("X模擬稿1100"))
        .map(|s| (s.hold, s.recheck))
        .collect();
    assert_eq!(x_p0, [(Some(Hold::Confirm), true)], "Pass 0 先標 Hold::Confirm");

    // Pass 0 → Pass 1 之間 X 與 M1 都被重存而換掉 story key。
    for (id, _, _) in &mut rows_p0 {
        *id = id.replacen("11000000:", "11009999:", 1);
    }
    server.set_queue(q1100, &rows_p0);
    let r = st.fetch(&c, &pw, hm(12, 28), auto(false)).unwrap();
    let x_p1: Vec<(Option<Hold>, bool)> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.file_name.starts_with("X模擬稿1100"))
        .map(|s| (s.hold, s.recheck))
        .collect();
    assert_eq!(x_p1, [(None, true)], "Pass 0→Pass 1 換 key 後仍應以節次｜slug 認回補寫");
    let m1_released = r
        .meta
        .stories
        .iter()
        .any(|s| s.file_name.starts_with("M1模擬稿1100") && s.hold.is_none());
    assert!(!m1_released, "可疑稿即使在複查換 key 也不得被放行自動寫入");
}

#[test]
fn p1_7c_reopen_restores_followed_for_same_day_recheck_and_clears_when_not_resumed() {
    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    let mut st = InewsState::default();
    for (h, m) in [(11, 0), (11, 1), (11, 56), (11, 57)] {
        st.fetch(&c, &pw, hm(h, m), auto(h == 11 && m == 0)).unwrap();
    }
    assert_eq!(st.fetch(&c, &pw, hm(12, 1), auto(false)).unwrap().meta.closed_show.as_deref(), Some("1100"));
    let saved_json = serde_json::to_string(&st.saved("1224")).unwrap();
    st.drop_session();

    // 重開同一播出日：接回 followed，30 分鐘後複查能撿回 1100 的晚到稿 X。
    let mut reopened = InewsState::default();
    let parsed: SavedSession = serde_json::from_str(&saved_json).unwrap();
    assert_eq!(parsed.swept_shows, vec!["1100".to_string()]);
    assert!(parsed.seen_slugs.iter().any(|s| s == "1100|A模擬稿1100"));
    reopened.set_resume(Some(parsed));
    reopened.fetch(&c, &pw, hm(12, 5), auto(true)).unwrap();
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B", "C", "X"]));
    reopened.fetch(&c, &pw, hm(12, 36), auto(false)).unwrap();
    let r = reopened.fetch(&c, &pw, hm(12, 37), auto(false)).unwrap();
    let rechecks: Vec<(&str, Option<Hold>)> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.recheck)
        .map(|s| (s.file_name.as_str(), s.hold))
        .collect();
    assert_eq!(
        rechecks,
        [("X模擬稿1100.txt", None)],
        "重開同播出日應接回 swept_shows 與 seen_slugs，只撿回新出現的 X，不可把舊稿 A/B/C 再倒出來"
    );
    reopened.drop_session();

    // 隔日重開（無 resume，等同不同播出日過濾後 set_resume(None)）：不複查未跟過的 1100。
    let mut next_day = InewsState::default();
    next_day.set_resume(None);
    next_day.fetch(&c, &pw, hm(12, 5), auto(true)).unwrap();
    next_day.fetch(&c, &pw, hm(12, 36), auto(false)).unwrap();
    let r = next_day.fetch(&c, &pw, hm(12, 37), auto(false)).unwrap();
    assert!(
        !r.meta.stories.iter().any(|s| s.file_name.starts_with("X模擬稿1100")),
        "隔日未接回 resume 時不得複查沒跟過的 1100"
    );
}

#[test]
fn p0_4_previous_sweep_pending_and_atomic_session_persistence() {
    let server = two_shows(None);
    let mut c = cfg(server.port);
    c.sweep_delay_minutes = 10;
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    // 1) session 遺失／損毀（set_resume(None)）：09:10 重開時後端不會再補掃 0800。
    let mut lost = InewsState::default();
    let r = lost.fetch(&c, &pw, hm(9, 10), auto(true)).unwrap();
    assert_eq!(r.meta.previous_show.as_deref(), Some("0800"));
    assert_eq!(r.meta.closed_show, None);
    assert!(!r.meta.previous_sweep_pending);
    lost.drop_session();

    // 2) 後端已補掃完並存檔（last_show=0900, swept_for=0900）：重開後不會再補掃 0800。
    let mut backend_only = InewsState::default();
    backend_only.set_resume(Some(SavedSession {
        day: "1224".into(),
        last_show: Some("0900".into()),
        swept_for: Some("0900".into()),
        followed: vec!["0800".into(), "0900".into()],
        ..Default::default()
    }));
    let r = backend_only.fetch(&c, &pw, hm(9, 10), auto(true)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    assert!(!r.meta.previous_sweep_pending);
    backend_only.drop_session();

    // 3) 換節尚未滿補掃延遲：重開後 0800 仍待補掃（previous_sweep_pending = true），滿延遲補掃後變 false。
    let mut waiting = InewsState::default();
    waiting.set_resume(Some(SavedSession {
        day: "1224".into(),
        last_show: Some("0800".into()),
        swept_for: Some("0800".into()),
        followed: vec!["0800".into()],
        ..Default::default()
    }));
    let r = waiting.fetch(&c, &pw, hm(8, 56), auto(true)).unwrap();
    assert_eq!(r.meta.closed_show, None);
    assert!(r.meta.previous_sweep_pending, "尚未滿補掃延遲前 previous_sweep_pending 必須為 true");
    let r = waiting.fetch(&c, &pw, hm(9, 5), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("0800"));
    assert!(!r.meta.previous_sweep_pending, "補掃完成後 previous_sweep_pending 必須變為 false");
    waiting.drop_session();

    // 4) 原子寫入與讀寫錯誤處理（使用暫存資料夾）：不留 .tmp、損毀檔記決策紀錄、跨日不接回、舊格式相容。
    let dir = std::env::temp_dir().join(format!("nst-p04-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let log_dir = dir.join("logs");
    let session_path = dir.join("state").join("inews-session.json");
    let saved = SavedSession {
        day: "1224".into(),
        last_show: Some("0900".into()),
        swept_for: Some("0900".into()),
        followed: vec!["0800".into(), "0900".into()],
        uncompared_sweeps: vec![],
        swept_shows: vec!["0800".into()],
        seen_slugs: vec!["0800|A".into()],
    };
    crate::inews_cmds::save_inews_session(&session_path, &saved).unwrap();
    assert!(session_path.exists());
    assert!(!session_path.with_file_name("inews-session.json.tmp").exists(), "原子寫入不應殘留 .tmp");
    assert_eq!(
        crate::inews_cmds::load_inews_session(&session_path, "1224", Some(&log_dir)),
        Some(saved.clone())
    );
    assert_eq!(
        crate::inews_cmds::load_inews_session(&session_path, "1225", Some(&log_dir)),
        None,
        "隔日不接續舊 session"
    );

    // 舊格式（沒有 followed 欄位）相容。
    std::fs::write(&session_path, r#"{"day":"1224","last_show":"0800","swept_for":"0800"}"#).unwrap();
    let legacy = crate::inews_cmds::load_inews_session(&session_path, "1224", Some(&log_dir)).unwrap();
    assert_eq!(legacy.last_show.as_deref(), Some("0800"));
    assert!(legacy.followed.is_empty());

    // 損毀檔回 None 並記進決策紀錄。
    std::fs::write(&session_path, "{broken json").unwrap();
    assert_eq!(
        crate::inews_cmds::load_inews_session(&session_path, "1224", Some(&log_dir)),
        None
    );
    let log_contents: String = std::fs::read_dir(&log_dir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok())
        .collect();
    assert!(log_contents.contains("[錯誤] 讀取 inews-session.json 失敗"), "{log_contents}");

    // 寫入失敗（目標是資料夾）回 Err，不可吞錯。
    let bad_target = dir.join("as-dir");
    std::fs::create_dir_all(&bad_target).unwrap();
    assert!(crate::inews_cmds::save_inews_session(&bad_target, &saved).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn uncompared_sweeps_persist_across_restart_until_marked_compared() {
    let server = two_shows(None);
    let mut c = cfg(server.port);
    c.sweep_delay_minutes = 10;
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    // 08:51 開始跟 0800 → 08:55:30 換節 → 09:05 補掃 0800（協作視窗未就緒，尚未呼叫 mark_sweeps_compared）
    let today = broadcast_days(taipei_now(), &c.broadcast_day_start).0;
    let other_day = if today == "1229" { "1230" } else { "1229" };
    let mut st = InewsState::default();
    st.fetch(&c, &pw, hm(8, 51), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(8, 55) + 30, auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(9, 5), auto(false)).unwrap();
    assert_eq!(r.meta.closed_show.as_deref(), Some("0800"));
    let saved_before_compare = st.saved(&today);
    assert_eq!(saved_before_compare.uncompared_sweeps, vec!["0800".to_string()]);
    st.drop_session();

    // 舊格式（沒有 uncompared_sweeps 欄位）仍可正常解析
    let legacy: SavedSession =
        serde_json::from_str(&format!(
            r#"{{"day":"{today}","last_show":"0900","swept_for":"0900","followed":["0800","0900"]}}"#
        ))
        .unwrap();
    assert!(legacy.uncompared_sweeps.is_empty());

    // 重開後還沒收到 0800 前呼叫 mark_sweeps_compared：不可提前清掉 uncompared_sweeps
    let mut reopened = InewsState::default();
    reopened.set_resume(Some(saved_before_compare.clone()));
    assert!(!reopened.mark_sweeps_compared(&today));
    let r = reopened.fetch(&c, &pw, hm(9, 6), auto(true)).unwrap();
    assert_eq!(r.meta.show, "0900");
    assert!(
        r.log_line.contains("補回未完成比對的補掃 0800"),
        "重開應補回未完成比對的補掃 0800：{}",
        r.log_line
    );
    assert!(
        r.meta.stories.iter().any(|s| s.show == "0800" && s.file_name.starts_with("合成早安稿0800")),
        "重開應重新載入 0800 已播出稿件"
    );
    assert!(
        r.ranges.iter().any(|rg| rg.show == "0800"),
        "ranges 應包含 0800 供 same_show_in_doc 比對"
    );
    assert_eq!(reopened.saved(&today).uncompared_sweeps, vec!["0800".to_string()]);

    // 播出日不符時不可清掉今天的 uncompared_sweeps
    assert!(!reopened.mark_sweeps_compared(other_day));
    assert_eq!(reopened.saved(&today).uncompared_sweeps, vec!["0800".to_string()]);

    // 協作比對完成後標記已比對，即從 uncompared_sweeps 清除
    assert!(reopened.mark_sweeps_compared(&today));
    let saved_after_compare = reopened.saved(&today);
    assert!(saved_after_compare.uncompared_sweeps.is_empty());
    reopened.drop_session();

    // 再次重開後不應重複補回 0800
    let mut reopened_again = InewsState::default();
    reopened_again.set_resume(Some(saved_after_compare));
    let r = reopened_again.fetch(&c, &pw, hm(9, 7), auto(true)).unwrap();
    assert!(!r.log_line.contains("補回未完成比對的補掃 0800"));
    assert!(r.meta.stories.iter().all(|s| s.show != "0800"));
}

#[test]
fn recheck_skips_abandoned_unswept_show_after_restart() {
    // 模擬 2026-12-28：09:10 在跟 0900 後中斷（沒補掃），中間隔了 1100，12:30 重開到 1200；
    // 30 分鐘後複查不得把中斷未補掃的 0900 翻出來補寫。
    let server = sim_server(&["0900", "1100", "1200"]);
    let q0900 = "51新聞台.SHOWS.0900.ONAIR";
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q0900, &sim_rows("0900", 32100, &["A", "B", "C"]));
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A", "B"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    let mut st = InewsState::default();
    st.fetch(&c, &pw, hm(9, 10), auto(true)).unwrap();
    let saved = st.saved("1228");
    assert!(saved.followed.contains(&"0900".to_string()));
    assert!(!saved.swept_shows.contains(&"0900".to_string()));
    st.drop_session();

    let mut reopened = InewsState::default();
    reopened.set_resume(Some(saved));
    reopened.fetch(&c, &pw, hm(12, 30), auto(true)).unwrap();
    server.set_queue(q0900, &sim_rows("0900", 32100, &["A", "B", "C", "X"]));
    reopened.fetch(&c, &pw, hm(13, 1), auto(false)).unwrap();
    let r = reopened.fetch(&c, &pw, hm(13, 2), auto(false)).unwrap();
    assert!(
        !r.meta.stories.iter().any(|s| s.show == "0900"),
        "未補掃的中斷節次 0900 不得在 13:02 被複查撿回"
    );
    assert!(
        !r.meta.time_rows.iter().any(|t| t.show == "0900"),
        "未補掃的中斷節次 0900 不得送出 time_rows"
    );
}

#[test]
fn recheck_skips_swept_show_older_than_two_hours() {
    // 0900 於 09:55 結束、10:05 補掃完；12:30（結束超過 2 小時）即使 0900 多出 X 也不再複查或校時。
    let server = sim_server(&["0900", "1000", "1200"]);
    let q0900 = "51新聞台.SHOWS.0900.ONAIR";
    let q1000 = "51新聞台.SHOWS.1000.ONAIR";
    server.set_queue(q0900, &sim_rows("0900", 32100, &["A", "B"]));
    server.set_queue(q1000, &sim_rows("1000", 35700, &["A"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    let mut st = InewsState::default();
    st.fetch(&c, &pw, hm(9, 10), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(9, 56), auto(false)).unwrap();
    let swept = st.fetch(&c, &pw, hm(10, 5), auto(false)).unwrap();
    assert_eq!(swept.meta.closed_show.as_deref(), Some("0900"));
    let saved = st.saved("1228");
    assert!(saved.swept_shows.contains(&"0900".to_string()));
    st.drop_session();

    // 12:00 重開、12:31 複查：0900 結束時間 09:55 距 12:31 已 2h36m (> 2h)。
    let mut later = InewsState::default();
    later.set_resume(Some(saved));
    later.fetch(&c, &pw, hm(12, 0), auto(true)).unwrap();
    server.set_queue(q0900, &sim_rows("0900", 32100, &["A", "B", "X"]));
    later.fetch(&c, &pw, hm(12, 31), auto(false)).unwrap();
    let r = later.fetch(&c, &pw, hm(12, 32), auto(false)).unwrap();
    assert!(
        !r.meta.stories.iter().any(|s| s.show == "0900"),
        "結束超過 2 小時的 0900 不得再複查"
    );
    assert!(
        !r.meta.time_rows.iter().any(|t| t.show == "0900"),
        "結束超過 2 小時的 0900 不得再送 time_rows"
    );
}

#[test]
fn recheck_age_handles_cross_midnight_shows() {
    // 02:00 分界下，00:30 複查時：2300（23:55 結束，距 35 分）仍在 2 小時內，
    // 2100（21:55 結束，距 2h35m）超過 2 小時應排除。
    let server = sim_server(&["2100", "2200", "2300", "2400"]);
    let q2100 = "51新聞台.SHOWS.2100.ONAIR";
    let q2200 = "51新聞台.SHOWS.2200.ONAIR";
    let q2300 = "51新聞台.SHOWS.2300.ONAIR";
    let q2400 = "51新聞台.SHOWS.2400.ONAIR";
    server.set_queue(q2100, &sim_rows("2100", 20 * 3600 + 55 * 60, &["A", "X"]));
    server.set_queue(q2200, &sim_rows("2200", 21 * 3600 + 55 * 60, &["A"]));
    server.set_queue(q2300, &sim_rows("2300", 22 * 3600 + 55 * 60, &["A", "Y"]));
    server.set_queue(q2400, &sim_rows("2400", 23 * 3600 + 55 * 60, &["A"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    let mut st = InewsState::default();
    st.set_resume(Some(SavedSession {
        day: "1228".into(),
        last_show: Some("2400".into()),
        swept_for: Some("2400".into()),
        followed: vec!["2100".into(), "2300".into(), "2400".into()],
        uncompared_sweeps: vec![],
        swept_shows: vec!["2100".into(), "2300".into()],
        seen_slugs: vec!["2100|A模擬稿2100".into(), "2300|A模擬稿2300".into()],
    }));
    st.fetch(&c, &pw, hm(0, 10), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(0, 41), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(0, 42), auto(false)).unwrap();
    let rechecks: Vec<&str> = r
        .meta
        .stories
        .iter()
        .filter(|s| s.recheck)
        .map(|s| s.file_name.as_str())
        .collect();
    assert_eq!(rechecks, ["Y模擬稿2300.txt"], "跨午夜只複查 2 小時內的 2300，排除逾時的 2100");
}

#[test]
fn legacy_session_without_swept_shows_does_not_dump_old_shows() {
    // 舊版 inews-session.json 只有 followed，沒有 swept_shows / seen_slugs：
    // 能正常反序列化，且重開後不會把舊節次全量當漏稿倒出。
    let json = r#"{"day":"1228","last_show":"1200","swept_for":"1200","followed":["1100","1200"]}"#;
    let parsed: SavedSession = serde_json::from_str(json).unwrap();
    assert!(parsed.swept_shows.is_empty());
    assert!(parsed.seen_slugs.is_empty());

    let server = sim_server(&["1100", "1200"]);
    let q1100 = "51新聞台.SHOWS.1100.ONAIR";
    server.set_queue(q1100, &sim_rows("1100", 39300, &["A", "B"]));
    server.set_queue(Q1200, &sim_rows("1200", 42900, &["A"]));
    let mut c = cfg(server.port);
    c.slot_spans.clear();
    let auto = |start| FetchMode::Auto { session_start: start };
    let pw = creds("secret");

    let mut st = InewsState::default();
    st.set_resume(Some(parsed));
    st.fetch(&c, &pw, hm(12, 10), auto(true)).unwrap();
    st.fetch(&c, &pw, hm(12, 41), auto(false)).unwrap();
    let r = st.fetch(&c, &pw, hm(12, 42), auto(false)).unwrap();
    assert!(
        !r.meta.stories.iter().any(|s| s.recheck && s.show == "1100"),
        "舊版 session 沒有 swept_shows/seen_slugs 時不得把 1100 全量倒出"
    );
}
