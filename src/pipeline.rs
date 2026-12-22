use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

use crate::crawler::{self, Config as CrawlConfig, Cookies, Event, Robots};
use std::sync::mpsc::Sender;

/// Everything a run needs; built from CLI args or the GUI form.
#[derive(Clone, Default)]
pub struct Params {
    pub url: String,
    pub out: Option<PathBuf>,
    pub cookie: Option<String>,
    pub headers: Vec<String>,
    pub include_hosts: Vec<String>,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub max_depth: u32,
    pub max_pages: usize,
    pub concurrency: usize,
    pub delay: u64,
    pub ignore_robots: bool,
    pub user_agent: String,
    pub with_videos: bool,
    pub max_videos: Option<usize>,
    pub ffmpeg: Option<String>,
}

#[derive(Default)]
pub struct Summary {
    pub output: PathBuf,
    pub entry_final: String,
    pub pages: usize,
    pub pages_skipped: usize,
    pub assets: usize,
    pub bytes: u64,
    pub rewritten: usize,
    pub failures: Vec<String>,
    pub videos_warnings: Vec<String>,
    pub cancelled: bool,
}

impl Summary {
    pub fn text(&self) -> String {
        let mb = self.bytes as f64 / 1024.0 / 1024.0;
        let mut s = String::new();
        s.push_str(&format!("output:    {}\n", self.output.display()));
        s.push_str(&format!("entry:     {}\n", self.entry_final));
        s.push_str(&format!(
            "pages:     {} crawled{}\n",
            self.pages,
            if self.pages_skipped > 0 {
                format!(", {} skipped (max-pages cap)", self.pages_skipped)
            } else {
                String::new()
            }
        ));
        s.push_str(&format!("assets:    {}\n", self.assets));
        s.push_str(&format!("size:      {mb:.1} MB\n"));
        s.push_str(&format!("rewritten: {} files\n", self.rewritten));
        if self.cancelled {
            s.push_str("status:    CANCELLED (partial copy kept)\n");
        }
        if self.failures.is_empty() {
            s.push_str("failures:  0\n");
        } else {
            s.push_str(&format!("failures:  {}\n", self.failures.len()));
            for f in self.failures.iter().take(20) {
                s.push_str(&format!("  FAIL {f}\n"));
            }
            if self.failures.len() > 20 {
                s.push_str(&format!("  ... and {} more\n", self.failures.len() - 20));
            }
        }
        for w in &self.videos_warnings {
            s.push_str(&format!("NOTE {w}\n"));
        }
        s
    }
}

fn send(report: &Option<Sender<Event>>, ev: Event) {
    if let Some(tx) = report {
        let _ = tx.send(ev);
    }
}

fn parse_headers(raw: &[String]) -> Result<reqwest::header::HeaderMap> {
    let mut map = reqwest::header::HeaderMap::new();
    for h in raw {
        let (n, v) = h
            .split_once(':')
            .with_context(|| format!("bad header '{h}' (expected 'Name: value')"))?;
        map.insert(
            reqwest::header::HeaderName::from_bytes(n.trim().as_bytes())?,
            reqwest::header::HeaderValue::from_str(v.trim())?,
        );
    }
    Ok(map)
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest silence from a server, not a limit on the whole download.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

fn client_with(params: &Params, connect: Duration, idle: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(&params.user_agent)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
        .read_timeout(idle)
        .build()?)
}

pub async fn run(
    params: Params,
    report: Option<Sender<Event>>,
    stop: Arc<AtomicBool>,
) -> Result<Summary> {
    let entry: Url = params.url.trim().parse().context("invalid entry URL")?;
    if !matches!(entry.scheme(), "http" | "https") {
        bail!("entry URL must be http(s)");
    }
    let Some(host) = entry.host_str().map(|s| s.to_string()) else {
        bail!("entry URL has no host");
    };

    let out = params
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from(crate::mapper::sanitize_segment(&format!("offline-{host}"))));
    // fail early with a clear message instead of an OS error on create_dir_all
    if let Some(s) = &params.out {
        let s = s.to_string_lossy();
        let bad = s.chars().enumerate().any(|(i, c)| {
            matches!(c, '<' | '>' | '"' | '|' | '?' | '*')
                || (c == ':' && !(i == 1 && s.as_bytes().get(2).map_or(false, |b| *b == b'\\')))
        });
        if bad {
            bail!("output dir '{s}' contains characters that are invalid in a Windows path");
        }
    }
    std::fs::create_dir_all(&out)?;

    send(&report, Event::Phase("checking robots.txt"));
    let client = client_with(&params, CONNECT_TIMEOUT, IDLE_TIMEOUT)?;
    // what may be crawled is also what may see the user's cookies and headers
    let mut allowed_hosts = vec![host.clone()];
    allowed_hosts.extend(crawler::www_twin(&entry));
    allowed_hosts.extend(params.include_hosts.iter().cloned());
    let cookies = Arc::new(Mutex::new(Cookies::new(
        params.cookie.as_deref().unwrap_or(""),
        parse_headers(&params.headers)?,
        allowed_hosts.clone(),
    )));

    let robots = if params.ignore_robots {
        None
    } else {
        let fetch = Robots::fetch(&client, &cookies, &entry);
        let Some(rb) = crawler::unless_stopped(&stop, fetch).await else {
            bail!("cancelled before anything was saved");
        };
        if !rb.allows(entry.path()) {
            bail!(
                "robots.txt disallows {} — if this is your own content, pass --ignore-robots",
                entry.path()
            );
        }
        Some(rb)
    };

    let cfg = Arc::new(CrawlConfig {
        out: out.clone(),
        primary_host: host.clone(),
        allowed_hosts,
        include_paths: params.include_paths.clone(),
        exclude_paths: params.exclude_paths.clone(),
        max_depth: params.max_depth,
        max_pages: params.max_pages,
        concurrency: params.concurrency.max(1),
        report: report.clone(),
        stop: stop.clone(),
    });

    let mut st = crawler::new_state(out.clone());
    st.enqueued.insert(entry.to_string());
    st.queue.push_back((entry.to_string(), 0, true));

    send(&report, Event::Phase("crawling"));
    if params.delay > 0 {
        // simple serial politeness mode
        loop {
            if stop.load(Ordering::Relaxed) {
                st.cancelled = true;
                break;
            }
            let batch = crawler::next_batch(&mut st, &cfg);
            if batch.is_empty() {
                break;
            }
            let mut futs = Vec::with_capacity(batch.len());
            for (u, d, _p) in batch {
                futs.push(crawler::process(&client, &cookies, &cfg, robots.as_ref(), u, d));
            }
            let work = futures::future::join_all(futs);
            let Some(items) = crawler::unless_stopped(&stop, work).await else {
                continue; // the check at the top of the loop ends the crawl
            };
            for it in items {
                crawler::merge(&mut st, it, &cfg);
            }
            tokio::time::sleep(std::time::Duration::from_millis(params.delay)).await;
            if let Some(tx) = &report {
                let _ = tx.send(Event::Progress {
                    pages: st.page_count,
                    assets: st.asset_count,
                    bytes: st.bytes,
                });
            }
        }
    } else {
        crawler::crawl(&client, &cookies, cfg, robots, &mut st).await;
    }

    if st.cancelled && st.page_count == 0 {
        bail!("cancelled before anything was saved");
    }
    if st.page_count == 0 {
        bail!(
            "nothing crawled - check the URL, your cookies/token, and network \
             (first failure: {})",
            st.failures.first().map(|f| f.as_str()).unwrap_or("none")
        );
    }

    let entry_final = st
        .redirects
        .get(entry.as_str())
        .cloned()
        .unwrap_or_else(|| entry.to_string());
    crawler::pin_entry(&mut st, &entry_final)?;

    if st.cancelled {
        let summary = Summary {
            output: out.clone(),
            entry_final,
            pages: st.page_count,
            pages_skipped: st.pages_skipped,
            assets: st.asset_count,
            bytes: st.bytes,
            rewritten: 0,
            failures: st.failures.clone(),
            videos_warnings: vec![],
            cancelled: true,
        };
        send(&report, Event::Finished(Ok(summary.text())));
        return Ok(summary);
    }

    send(&report, Event::Phase("rewriting links"));
    let rewritten = crate::rewrite::rewrite_all(&st)?;

    let mut videos_warnings = Vec::new();
    if params.with_videos {
        send(&report, Event::Phase("downloading videos"));
        videos_warnings = crate::videos::process(
            &st,
            None,
            params.max_videos,
            params.ffmpeg.clone(),
            &report,
            Some(stop.as_ref()),
        )
        .await?;
    }

    let summary = Summary {
        output: out.clone(),
        entry_final,
        pages: st.page_count,
        pages_skipped: st.pages_skipped,
        assets: st.asset_count,
        bytes: st.bytes,
        rewritten,
        failures: st.failures.clone(),
        videos_warnings,
        // ABORT during the video phase: the mirror itself is complete
        cancelled: stop.load(Ordering::Relaxed),
    };

    let report_text = format!(
        "offline-copy report\nentry: {} -> {}\noutput: {}\npages: {} (skipped {})\nassets: {}\nbytes: {}\nfailures: {}\n",
        entry,
        summary.entry_final,
        out.display(),
        summary.pages,
        summary.pages_skipped,
        summary.assets,
        summary.bytes,
        summary.failures.join(" | "),
    );
    std::fs::write(out.join("_offline-copy-report.txt"), report_text)?;

    send(&report, Event::Finished(Ok(summary.text())));
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Instant;

    /// Answers "/robots.txt" with 404 and "/" with a page linking to `/stuck`;
    /// anything else gets `partial` and then silence on an open connection.
    fn stalling_site(partial: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let html = r#"<a href="/stuck">x</a>"#;
                let reply = match path.as_str() {
                    "/robots.txt" => "HTTP/1.1 404 No\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_string(),
                    "/" => format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{html}",
                        html.len()
                    ),
                    _ => partial.to_string(),
                };
                let _ = s.write_all(reply.as_bytes());
                open.push(s);
            }
        });
        base
    }

    fn params(url: String, out: &std::path::Path, delay: u64) -> Params {
        Params {
            url,
            out: Some(out.to_path_buf()),
            max_depth: 3,
            max_pages: 10,
            concurrency: 2,
            delay,
            user_agent: "test".into(),
            ..Params::default()
        }
    }

    fn out_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("offline-copy-pipe-{}-{tag}", std::process::id()))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_server_times_out() {
        for partial in ["", "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nsome"] {
            let url = stalling_site(partial) + "/stuck";
            let p = params(url.clone(), std::path::Path::new("unused"), 0);
            let client = client_with(&p, CONNECT_TIMEOUT, Duration::from_millis(300)).unwrap();
            let cookies = Arc::new(Mutex::new(Cookies::default()));
            let get = crawler::fetch_once(&client, &cookies, &url);
            let r = tokio::time::timeout(Duration::from_secs(5), get).await;
            assert!(r.expect("no timeout").is_err());
        }
    }

    /// ABORT while a request hangs, long before its timeout.
    #[tokio::test(flavor = "multi_thread")]
    async fn abort_does_not_wait_for_a_stalled_request() {
        for (delay, path) in [(0, "/"), (1, "/"), (0, "/stuck")] {
            let out = out_dir(&format!("abort-{delay}-{}", path.len()));
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(700));
                stop2.store(true, Ordering::Relaxed);
            });
            let run = run(params(stalling_site("") + path, &out, delay), None, stop);
            let t = Instant::now();
            let r = tokio::time::timeout(Duration::from_secs(5), run).await;
            let r = r.unwrap_or_else(|_| panic!("abort ignored (delay {delay}, {path})"));
            assert!(t.elapsed() >= Duration::from_millis(600), "finished before the abort");
            if path == "/" {
                let summary = r.unwrap();
                assert!(summary.cancelled);
                assert_eq!(summary.pages, 1);
                assert!(out.join("index.html").exists(), "partial copy kept");
            } else {
                assert_eq!(r.err().unwrap().to_string(), "cancelled before anything was saved");
            }
            let _ = std::fs::remove_dir_all(&out);
        }
    }
}