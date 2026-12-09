use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::Message;
use url::Url;

use crate::crawler::Event;

/// Keeps the spawned login browser alive and kills it when done.
struct BrowserGuard(Child);
impl Drop for BrowserGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn find_browser() -> Option<PathBuf> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let pf86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| "C:\\Program Files (x86)".into());
    let lad = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let candidates = [
        PathBuf::from(&pf).join(r"Google\Chrome\Application\chrome.exe"),
        PathBuf::from(&pf86).join(r"Google\Chrome\Application\chrome.exe"),
        PathBuf::from(&pf86).join(r"Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(&pf).join(r"Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(&lad).join(r"Google\Chrome\Application\chrome.exe"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

/// Find the current page target's WebSocket debugger URL on `port`,
/// normalizing the authority so the port is always explicit.
fn find_page_ws_url(port: u16) -> Option<String> {
    let list = http_get_json(port, "/json/list").ok()?;
    for t in list.as_array()? {
        if t["type"] == "page" {
            let ws = t["webSocketDebuggerUrl"].as_str()?;
            let ws = if ws.contains("://localhost:") || ws.contains("://127.0.0.1:") {
                ws.to_string()
            } else if let Some(rest) = ws.strip_prefix("ws://localhost") {
                format!("ws://127.0.0.1:{port}{rest}")
            } else if let Some(rest) = ws.strip_prefix("ws://127.0.0.1") {
                format!("ws://127.0.0.1:{port}{rest}")
            } else {
                ws.to_string()
            };
            return Some(ws);
        }
    }
    None
}

/// Minimal HTTP/1.1 GET for the CDP localhost endpoints (handles chunked
/// bodies and servers that keep the connection open).
fn http_get_json(port: u16, path: &str) -> Result<Value> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).context("connecting to CDP port")?;
    s.set_read_timeout(Some(Duration::from_millis(400))).ok();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    s.write_all(req.as_bytes())?;

    // read until the advertised Content-Length is satisfied (or the server
    // closes / goes quiet) - a plain read_to_end hangs on keep-alive servers
    let mut raw: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut content_length: Option<usize> = None;
    loop {
        if Instant::now() > deadline {
            break;
        }
        if let (Some(n), Ok(text)) = (content_length, std::str::from_utf8(&raw)) {
            if let Some(i) = text.find("\r\n\r\n") {
                if text.len() >= i + 4 + n {
                    break;
                }
            }
        }
        let mut chunk = [0u8; 4096];
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if content_length.is_none() {
                    if let Ok(text) = std::str::from_utf8(&raw) {
                        if let Some(i) = text.find("\r\n\r\n") {
                            for line in text[..i].to_ascii_lowercase().lines() {
                                if let Some(v) = line.strip_prefix("content-length:") {
                                    content_length = v.trim().parse::<usize>().ok();
                                }
                            }
                        }
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(_) => break,
        }
    }

    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow!("bad CDP response"))?;
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut out = String::new();
        let mut rest = body;
        loop {
            let Some(line_end) = rest.find("\r\n") else { break };
            let size = usize::from_str_radix(
                rest[..line_end].trim().split(';').next().unwrap_or("0"),
                16,
            )
            .unwrap_or(0);
            if size == 0 {
                break;
            }
            rest = &rest[line_end + 2..];
            let take = size.min(rest.len());
            out.push_str(&rest[..take]);
            rest = &rest[(take + 2).min(rest.len())..];
        }
        out
    } else {
        body.to_string()
    };
    Ok(serde_json::from_str(body.trim_start())?)
}

/// Open a real browser, let the user log in, and harvest the site cookies via
/// Chrome DevTools Protocol (includes HttpOnly cookies). Finishes when `stop`
/// is set (the DONE button) or the browser is closed. Returns "k=v; k2=v2".
pub fn capture(entry_url: String, status: &Sender<Event>, stop: Arc<AtomicBool>) -> Result<String> {
    let url = Url::parse(&entry_url)?;
    let host = url.host_str().unwrap_or("").to_string();
    if host.is_empty() {
        bail!("entry URL has no host");
    }

    let browser = find_browser().ok_or_else(|| anyhow!("no Chrome or Edge found on this machine"))?;
    let profile = std::env::temp_dir().join(format!("offline-copy-login-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&profile);
    let child = Command::new(&browser)
        .arg("--remote-debugging-port=0")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--incognito",
            "--disable-sync",
        ])
        .arg(&entry_url)
        .spawn()?;
    let mut guard = BrowserGuard(child);
    let _ = status.send(Event::Line(format!(
        "login browser opened ({}) - log in to the site, then press DONE",
        browser.display()
    )));

    // Chromium picked a free port for us; it is written to DevToolsActivePort
    let port_file = profile.join("DevToolsActivePort");
    let deadline = Instant::now() + Duration::from_secs(25);
    let port: u16 = loop {
        if stop.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        if guard.0.try_wait()?.is_some() {
            bail!("browser was closed before the debugger started");
        }
        if Instant::now() > deadline {
            bail!("browser debugger port file never appeared");
        }
        if let Ok(text) = std::fs::read_to_string(&port_file) {
            if let Some(first) = text.lines().next() {
                if let Ok(p) = first.trim().parse::<u16>() {
                    break p;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    };

    // ---- wait for the CDP endpoint and grab a page target ----
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut ws_url = loop {
        if stop.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        if guard.0.try_wait()?.is_some() {
            bail!("browser was closed before the login page finished loading");
        }
        if Instant::now() > deadline {
            bail!("browser debugger did not start in time");
        }
        if let Some(f) = find_page_ws_url(port) {
            break f;
        }
        std::thread::sleep(Duration::from_millis(400));
    };

    let _ = status.send(Event::Phase("capturing cookies"));

    let mut conn: Option<tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>> =
        None;
    let mut last_header: Option<String> = None;
    let mut last_names: usize = 0;
    let mut next_id = 0u64;
    let started = Instant::now();

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if guard.0.try_wait()?.is_some() {
            let _ = status.send(Event::Line("login browser closed by user".into()));
            break;
        }
        if started.elapsed() > Duration::from_secs(600) {
            let _ = status.send(Event::Line("cookie capture timed out after 10 minutes".into()));
            break;
        }

        // ensure connection (re-discover the live page target each time)
        if conn.is_none() {
            if let Some(fresh) = find_page_ws_url(port) {
                ws_url = fresh;
            }
            match tungstenite::connect(ws_url.as_str()) {
                Ok((ws, _)) => conn = Some(ws),
                Err(e) => {
                    let _ = status.send(Event::Line(format!("CDP reconnect failed: {e}")));
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let ws = conn.as_mut().unwrap();

        // ask for cookies
        next_id += 1;
        let id = next_id;
        let req = json!({"id": id, "method": "Network.getCookies", "params": {"urls": [entry_url]}});
        if let Err(e) = ws.send(Message::text(req.to_string())) {
            let _ = status.send(Event::Line(format!("CDP lost: {e} - reconnecting")));
            conn = None;
            continue;
        }

        // read until the reply for this id
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got: Option<Value> = None;
        loop {
            if Instant::now() > deadline {
                break;
            }
            match ws.get_ref() {
                tungstenite::stream::MaybeTlsStream::Plain(s) => {
                    s.set_read_timeout(Some(Duration::from_millis(300))).ok();
                }
                _ => {}
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        if v["id"] == json!(id) {
                            got = Some(v);
                            break;
                        }
                    }
                }
                Ok(Message::Ping(p)) => {
                    ws.send(Message::Pong(p)).ok();
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(e) => {
                    let _ = status.send(Event::Line(format!("CDP lost: {e} - reconnecting")));
                    conn = None;
                    break;
                }
            }
        }

        if let Some(v) = got {
            let cookies = v["result"]["cookies"].as_array().cloned().unwrap_or_default();
            let mut seen = std::collections::BTreeMap::new();
            for c in &cookies {
                if let (Some(n), Some(val)) = (c["name"].as_str(), c["value"].as_str()) {
                    if !n.is_empty() {
                        seen.insert(n.to_string(), val.to_string());
                    }
                }
            }
            let pairs: Vec<String> = seen.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
            last_names = pairs.len();
            last_header = Some(pairs.join("; "));
            if last_names > 0 {
                let _ = status.send(Event::Line(format!(
                    "cookie capture: {last_names} cookie(s) for {host} - press DONE when logged in"
                )));
            }
        }

        // wait up to 1.5s, checking stop frequently
        for _ in 0..10 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    // one last read with the browser still alive so DONE captures fresh cookies
    if conn.is_some() {
        if let Some(ws) = conn.as_mut() {
            next_id += 1;
            let req = json!({"id": next_id, "method": "Network.getCookies", "params": {"urls": [entry_url]}});
            if ws.send(Message::text(req.to_string())).is_ok() {
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    if Instant::now() > deadline {
                        break;
                    }
                    match ws.get_ref() {
                        tungstenite::stream::MaybeTlsStream::Plain(s) => {
                            s.set_read_timeout(Some(Duration::from_millis(250))).ok();
                        }
                        _ => {}
                    }
                    match ws.read() {
                        Ok(Message::Text(t)) => {
                            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                if v["id"] == json!(next_id) {
                                    let cookies =
                                        v["result"]["cookies"].as_array().cloned().unwrap_or_default();
                                    let mut seen = std::collections::BTreeMap::new();
                                    for c in &cookies {
                                        if let (Some(n), Some(val)) =
                                            (c["name"].as_str(), c["value"].as_str())
                                        {
                                            if !n.is_empty() {
                                                seen.insert(n.to_string(), val.to_string());
                                            }
                                        }
                                    }
                                    let pairs: Vec<String> = seen
                                        .into_iter()
                                        .map(|(k, v)| format!("{k}={v}"))
                                        .collect();
                                    if !pairs.is_empty() {
                                        last_names = pairs.len();
                                        last_header = Some(pairs.join("; "));
                                    }
                                    break;
                                }
                            }
                        }
                        Ok(Message::Ping(p)) => {
                            ws.send(Message::Pong(p)).ok();
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    drop(guard); // closes the login browser
    let _ = std::fs::remove_dir_all(&profile);

    match &last_header {
        Some(h) if !h.is_empty() => {
            let _ = status.send(Event::Cookies {
                header: h.clone(),
                names: last_names,
            });
            Ok(h.clone())
        }
        _ => {
            bail!("no cookies were captured - log in to the site in the browser window first")
        }
    }
}
