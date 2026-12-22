use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

pub fn build_client(params: &Params) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(&params.user_agent)
        .redirect(reqwest::redirect::Policy::none())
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
    let client = build_client(&params)?;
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
        let rb = Robots::fetch(&client, &cookies, &entry).await;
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
        while !st.queue.is_empty() {
            if stop.load(Ordering::Relaxed) {
                st.cancelled = true;
                break;
            }
            let batch = crawler::next_batch(&mut st, &cfg);
            let mut futs = Vec::with_capacity(batch.len());
            for (u, d, _p) in batch {
                futs.push(crawler::process(&client, &cookies, &cfg, robots.as_ref(), u, d));
            }
            for it in futures::future::join_all(futs).await {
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
