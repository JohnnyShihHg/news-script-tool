//! 純 std `TcpStream` FTP 協定實作與連線測試。

use super::types::Credentials;
use news_script_core::config::InewsConfig;
use news_script_core::inews::{self, ListEntry, ListKind};
use news_script_core::parse;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

const IO_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub text: String,
}

impl Reply {
    fn is(&self, class: u16) -> bool {
        self.code / 100 == class
    }
}

#[derive(Debug)]
pub enum FtpError {
    Io(std::io::Error),
    Reply { command: String, reply: Reply },
    Protocol(String),
}

impl std::fmt::Display for FtpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FtpError::Io(e) => write!(f, "連線錯誤：{e}"),
            FtpError::Reply { command, reply } => {
                write!(f, "{command} 失敗：{} {}", reply.code, reply.text.trim())
            }
            FtpError::Protocol(s) => write!(f, "{s}"),
        }
    }
}

impl From<std::io::Error> for FtpError {
    fn from(e: std::io::Error) -> Self {
        FtpError::Io(e)
    }
}

pub(super) type FtpResult<T> = Result<T, FtpError>;

/// `227 Entering Passive Mode (10,3,125,1,195,80)` → 10.3.125.1:50000。
pub fn parse_pasv(text: &str) -> Option<SocketAddr> {
    let start = text.find('(')?;
    let end = text[start..].find(')')? + start;
    let nums: Vec<u8> = text[start + 1..end]
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    if nums.len() != 6 {
        return None;
    }
    let ip = Ipv4Addr::new(nums[0], nums[1], nums[2], nums[3]);
    Some(SocketAddr::new(
        IpAddr::V4(ip),
        u16::from(nums[4]) * 256 + u16::from(nums[5]),
    ))
}

pub struct FtpSession {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    peer: IpAddr,
    pub banner: String,
}

impl FtpSession {
    pub fn connect(host: &str, port: u16) -> FtpResult<Self> {
        let addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(FtpError::Protocol(format!("找不到主機 {host}")));
        }
        // 多組 A 紀錄（如公司 HA）依序嘗試，連不上切下一台。
        let mut last_err = None;
        let mut connected = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, IO_TIMEOUT) {
                Ok(stream) => {
                    connected = Some((addr, stream));
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let (addr, stream) = match connected {
            Some(pair) => pair,
            None => {
                return Err(FtpError::Io(
                    last_err.unwrap_or_else(|| std::io::Error::other("連線失敗")),
                ))
            }
        };
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let writer = stream.try_clone()?;
        let mut session = FtpSession {
            reader: BufReader::new(stream),
            writer,
            peer: addr.ip(),
            banner: String::new(),
        };
        let banner = session.read_reply()?;
        if banner.code != 220 {
            return Err(FtpError::Reply {
                command: "連線".into(),
                reply: banner,
            });
        }
        session.banner = banner.text.trim().to_string();
        Ok(session)
    }

    pub fn read_reply(&mut self) -> FtpResult<Reply> {
        let first = self.read_line()?;
        let code = parse_code(&first)
            .ok_or_else(|| FtpError::Protocol(format!("看不懂的回應：{first}")))?;
        let mut text = first.get(4..).unwrap_or("").to_string();
        if first.as_bytes().get(3) == Some(&b'-') {
            let end = format!("{code} ");
            loop {
                let line = self.read_line()?;
                text.push('\n');
                if let Some(rest) = line.strip_prefix(&end) {
                    text.push_str(rest);
                    break;
                }
                text.push_str(&line);
            }
        }
        Ok(Reply { code, text })
    }

    fn read_line(&mut self) -> FtpResult<String> {
        let mut buf = Vec::new();
        let n = self.reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Err(FtpError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "伺服器關閉了連線",
            )));
        }
        Ok(String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    /// 送一個指令：純 UTF-8、CRLF 結尾、不帶 BOM。
    pub fn command(&mut self, line: &str) -> FtpResult<Reply> {
        self.writer.write_all(format!("{line}\r\n").as_bytes())?;
        self.writer.flush()?;
        self.read_reply()
    }

    fn expect(&mut self, line: &str, class: u16) -> FtpResult<Reply> {
        let reply = self.command(line)?;
        if reply.is(class) {
            Ok(reply)
        } else {
            // 錯誤訊息遮罩密碼。
            let command = if line.starts_with("PASS ") {
                "PASS".to_string()
            } else {
                line.to_string()
            };
            Err(FtpError::Reply { command, reply })
        }
    }

    pub fn login(&mut self, user: &str, pass: &str) -> FtpResult<()> {
        let reply = self.command(&format!("USER {user}"))?;
        match reply.code {
            230 => {}
            331 | 332 => {
                self.expect(&format!("PASS {pass}"), 2)?;
            }
            _ => {
                return Err(FtpError::Reply {
                    command: "USER".into(),
                    reply,
                })
            }
        }
        self.expect("TYPE A", 2)?;
        self.expect("SITE FORMAT=3NSML", 2)?;
        Ok(())
    }

    pub fn cwd(&mut self, path: &str) -> FtpResult<()> {
        self.expect(&format!("CWD {path}"), 2).map(|_| ())
    }

    fn open_data(&mut self) -> FtpResult<TcpStream> {
        let reply = self.expect("PASV", 2)?;
        let mut addr = parse_pasv(&reply.text)
            .ok_or_else(|| FtpError::Protocol(format!("看不懂的 PASV 回應：{}", reply.text)))?;
        // 伺服器在 NAT 後面回 0.0.0.0 時改連控制端 IP。
        if addr.ip().is_unspecified() {
            addr.set_ip(self.peer);
        }
        let data = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
        data.set_read_timeout(Some(IO_TIMEOUT))?;
        Ok(data)
    }

    fn transfer(&mut self, line: &str) -> FtpResult<Option<Vec<u8>>> {
        let mut data = self.open_data()?;
        let reply = self.command(line)?;
        if reply.code == 550 {
            return Ok(None);
        }
        if !reply.is(1) {
            return Err(FtpError::Reply {
                command: line.to_string(),
                reply,
            });
        }
        let mut buf = Vec::new();
        data.read_to_end(&mut buf)?;
        drop(data);
        let done = self.read_reply()?;
        if !done.is(2) {
            return Err(FtpError::Reply {
                command: line.to_string(),
                reply: done,
            });
        }
        Ok(Some(buf))
    }

    /// 空 queue（550）回傳空清單。
    pub fn list(&mut self) -> FtpResult<Vec<ListEntry>> {
        let bytes = self.transfer("LIST")?.unwrap_or_default();
        Ok(inews::parse_list(&parse::decode_and_normalize(&bytes)))
    }

    pub fn retr(&mut self, name: &str) -> FtpResult<String> {
        match self.transfer(&format!("RETR {name}"))? {
            Some(bytes) => Ok(parse::decode_and_normalize(&bytes)),
            None => Err(FtpError::Protocol(format!("讀不到稿件 {name}（550）"))),
        }
    }

    pub fn quit(mut self) {
        let _ = self.command("QUIT");
    }
}

fn parse_code(line: &str) -> Option<u16> {
    let code = line.get(..3)?;
    if code.chars().all(|c| c.is_ascii_digit()) {
        code.parse().ok()
    } else {
        None
    }
}

/// 測試連線：全新連線登入、進根目錄、數節次。
pub fn test_connection(cfg: &InewsConfig, creds: &Credentials) -> Result<String, String> {
    let mut s = FtpSession::connect(&cfg.server, cfg.port)
        .map_err(|e| format!("連不上 {}：{e}", cfg.server))?;
    let banner = s.banner.clone();
    s.login(&creds.user, &creds.pass)
        .map_err(|e| format!("登入失敗：{e}"))?;
    s.cwd(&cfg.root)
        .map_err(|e| format!("登入成功，但進不了 {}：{e}", cfg.root))?;
    let shows = s
        .list()
        .map_err(|e| format!("登入成功，但列不出 {}：{e}", cfg.root))?;
    let n = shows
        .iter()
        .filter(|e| e.kind == ListKind::Folder && inews::show_start(&e.name).is_some())
        .count();
    s.quit();
    Ok(format!("登入成功（{banner}）。{} 底下有 {n} 個節次。", cfg.root))
}
