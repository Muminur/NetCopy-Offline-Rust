use anyhow::{bail, Result};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use url::Url;

use crate::mapper;

// ---------- progress events ----------

#[derive(Clone)]
pub enum Event {
    /// A log line for the user (PAGE/ASSET/FAIL/VIDEO ...)
    Line(String),
    /// Named phase transition ("crawling", "rewriting links", ...)
    Phase(&'static str),
    /// Live counters
    Progress {
        pages: usize,
        assets: usize,
        bytes: u64,
    },
    /// Cookie capture succeeded; header is "k=v; k2=v2"
    Cookies { header: String, names: usize },
    /// Cookie capture ended (Err = nothing captured)
    CaptureDone(Result<String, String>),
    /// Direct video download ended; Ok = finished file path
    DownloadDone(Result<String, String>),
    /// Final human-readable summary (also on error, as Err)
    Finished(Result<String, String>),
}

/// Send a log line to whoever renders the run (CLI printer thread or GUI log).
/// Nothing is printed here: the receiver is the only place that outputs lines.
pub fn report_line(cfg: &Config, line: String) {
    if let Some(tx) = &cfg.report {
        let _ = tx.send(Event::Line(line));
    }
}

// ---------- cookies ----------

/// Everything secret that goes into requests, and which host may see it.
///
/// Cookies and headers given by the user go to the entry host, its www twin
/// and the --include-host hosts only. Cookies set by a server go back to that server
/// (or its Domain) only. Redirects can lead anywhere, so this is checked for
/// every single request.
#[derive(Default)]
pub struct Cookies {
    user: BTreeMap<String, String>,
    extra: HeaderMap,
    trusted: Vec<String>,
    /// (host, also sent to subdomains) -> name -> value
    jar: BTreeMap<(String, bool), BTreeMap<String, String>>,
}

impl Cookies {
    pub fn new(user: &str, extra: HeaderMap, trusted: Vec<String>) -> Self {
        let user = user
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .map(|(n, v)| (n.trim().to_string(), v.trim().to_string()))
            .collect();
        Cookies { user, extra, trusted, jar: BTreeMap::new() }
    }

    /// The headers to send with a request to `url`.
    pub fn headers_for(&self, url: &Url) -> Result<HeaderMap> {
        let host = url.host_str().unwrap_or("");
        let trusted = self.trusted.iter().any(|h| h == host);
        let mut headers = if trusted { self.extra.clone() } else { HeaderMap::new() };
        let mut cookies = if trusted { self.user.clone() } else { BTreeMap::new() };
        for ((domain, subdomains), set) in &self.jar {
            if host == domain || (*subdomains && is_subdomain(host, domain)) {
                cookies.extend(set.clone());
            }
        }
        if !cookies.is_empty() {
            let line: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
            headers.insert(COOKIE, HeaderValue::from_str(&line.join("; "))?);
        }
        Ok(headers)
    }

    /// Remember the Set-Cookie headers of a response from `url`.
    pub fn absorb(&mut self, url: &Url, headers: &HeaderMap) {
        let host = url.host_str().unwrap_or("");
        for sc in headers.get_all(SET_COOKIE) {
            let mut parts = sc.to_str().unwrap_or("").split(';');
            let Some((n, v)) = parts.next().and_then(|kv| kv.split_once('=')) else { continue };
            let domain = parts
                .filter_map(|a| a.split_once('='))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case("domain"))
                .map(|(_, d)| d.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|d| !d.is_empty() && d.contains('.') && url.domain().is_some());
            let scope = match domain {
                Some(d) if d == host || is_subdomain(host, &d) => (d, true),
                Some(_) => continue, // a host can't set cookies for someone else
                None => (host.to_string(), false),
            };
            self.jar.entry(scope).or_default().insert(n.trim().to_string(), v.trim().to_string());
        }
    }
}

fn is_subdomain(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))
}
// ---------- robots ----------

pub struct Robots {
    rules: Vec<(bool, String)>,
    found: bool,
}

impl Robots {
    pub async fn fetch(
        client: &reqwest::Client,
        cookies: &Arc<Mutex<Cookies>>,
        entry: &Url,
    ) -> Robots {
        let mut u = entry.clone();
        u.set_path("/robots.txt");
        u.set_query(None);
        let mut found = false;
        let mut rules = Vec::new();
        if let Ok(f) = fetch_once(client, cookies, u.as_str()).await {
            if f.status == 200 {
                found = true;
                let text = String::from_utf8_lossy(&f.body);
                let mut applies = false;
                let mut in_agents = false; // several User-agent lines share one group
                for line in text.lines() {
                    let line = line.split('#').next().unwrap_or("").trim();
                    if let Some((k, v)) = line.split_once(':') {
                        let k = k.trim().to_ascii_lowercase();
                        let v = v.trim().to_string();
                        match k.as_str() {
                            "user-agent" => {
                                let ours =
                                    v == "*" || v.to_ascii_lowercase().contains("offline-copy");
                                applies = ours || (in_agents && applies);
                                in_agents = true;
                                continue;
                            }
                            "allow" if applies => rules.push((true, v)),
                            "disallow" if applies => {
                                if !v.is_empty() {
                                    rules.push((false, v))
                                }
                            }
                            _ => {}
                        }
                        in_agents = false;
                    }
                }
            }
        }
        Robots { rules, found }
    }

    /// Longest matching prefix wins; no match means allowed.
    pub fn allows(&self, path: &str) -> bool {
        if !self.found {
            return true;
        }
        let mut best: Option<(bool, usize)> = None;
        for (allow, prefix) in &self.rules {
            if path.starts_with(prefix.as_str()) {
                let len = prefix.len();
                if best.map_or(true, |(_, l)| len > l) {
                    best = Some((*allow, len));
                }
            }
        }
        best.map_or(true, |(a, _)| a)
    }
}

// ---------- fetching ----------

pub struct Fetched {
    pub final_url: Url,
    pub status: u16,
    pub headers: HeaderMap,
    pub body: bytes::Bytes,
    pub hops: Vec<String>,
}

pub async fn fetch_once(
    client: &reqwest::Client,
    cookies: &Arc<Mutex<Cookies>>,
    url: &str,
) -> Result<Fetched> {
    let mut current: Url = url.parse()?;
    let mut hops = vec![current.to_string()];
    loop {
        let headers = cookies.lock().unwrap().headers_for(&current)?;
        let resp = client.get(current.clone()).headers(headers).send().await?;
        cookies.lock().unwrap().absorb(&current, resp.headers());
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) else {
                bail!("redirect {status} without Location header at {current}");
            };
            let next = current.join(loc)?;
            hops.push(next.to_string());
            current = next;
            if hops.len() > 10 {
                bail!("too many redirects");
            }
            continue;
        }
        let headers = resp.headers().clone();
        let body = resp.bytes().await?;
        return Ok(Fetched { final_url: current, status, headers, body, hops });
    }
}

// ---------- crawl state ----------

pub struct Ref {
    pub attr: String,
    pub raw: String,
}

pub struct PageRec {
    pub file: String,
    pub final_url: String,
    pub base_tag: Option<String>,
    pub is_css: bool,
}

pub struct State {
    pub out: PathBuf,
    pub queue: VecDeque<(String, u32, bool)>, // url, depth, pageish
    pub enqueued: HashSet<String>,
    pub saved: HashMap<String, String>,       // final url -> rel path
    pub redirects: HashMap<String, String>,   // url -> final url
    pub pages: Vec<PageRec>,
    pub failures: Vec<String>,
    pub page_count: usize,
    pub asset_count: usize,
    pub bytes: u64,
    pub pages_skipped: usize,
    pub cancelled: bool,
}

pub struct Config {
    pub out: PathBuf,
    pub primary_host: String,
    pub allowed_hosts: Vec<String>,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub max_depth: u32,
    pub max_pages: usize,
    pub concurrency: usize,
    /// GUI/CLI progress stream
    pub report: Option<std::sync::mpsc::Sender<Event>>,
    /// cooperative cancellation
    pub stop: Arc<AtomicBool>,
}

pub struct Item {
    pub final_url: String,
    pub hops: Vec<String>,
    pub ok: bool,
    pub error: Option<String>,
    pub is_page: bool,
    pub rel: Option<String>,
    pub rec: Option<PageRec>,
    pub bytes_len: u64,
    pub new: Vec<(String, u32, bool)>,
}

/// "example.com" for "www.example.com" and the other way round. Sites use the
/// two interchangeably; any other subdomain counts as a different host.
pub fn www_twin(u: &Url) -> Option<String> {
    let host = u.domain()?;
    match host.strip_prefix("www.") {
        Some(apex) => apex.contains('.').then(|| apex.to_string()),
        None => host.contains('.').then(|| format!("www.{host}")),
    }
}

fn allowed(cfg: &Config, u: &Url) -> bool {
    let host = u.host_str().unwrap_or("");
    if host != cfg.primary_host && !cfg.allowed_hosts.iter().any(|h| h == host) {
        return false;
    }
    let path = u.path();
    if !cfg.include_paths.is_empty()
        && !cfg.include_paths.iter().any(|p| path.contains(p.as_str()))
    {
        return false;
    }
    if cfg.exclude_paths.iter().any(|p| path.contains(p.as_str())) {
        return false;
    }
    true
}

fn html_refs(html: &str) -> (Vec<Ref>, Option<String>) {
    let mut refs: Vec<(usize, Ref)> = Vec::new();
    let dbl = Regex::new(r#"(?i)\b(href|src|poster|data|srcset)\s*=\s*"([^"]*)""#).unwrap();
    let sgl = Regex::new(r#"(?i)\b(href|src|poster|data|srcset)\s*=\s*'([^']*)'"#).unwrap();
    for c in dbl.captures_iter(html) {
        refs.push((
            c.get(0).unwrap().start(),
            Ref {
                attr: c[1].to_ascii_lowercase(),
                raw: c[2].to_string(),
            },
        ));
    }
    for c in sgl.captures_iter(html) {
        refs.push((
            c.get(0).unwrap().start(),
            Ref {
                attr: c[1].to_ascii_lowercase(),
                raw: c[2].to_string(),
            },
        ));
    }
    refs.sort_by_key(|(pos, _)| *pos);

    let base_re = Regex::new(r#"(?i)<base\b[^>]*>"#).unwrap();
    let base_tag = base_re.find(html).map(|m| m.as_str().to_string());

    (refs.into_iter().map(|(_, r)| r).collect(), base_tag)
}

fn css_refs(css: &str) -> Vec<String> {
    // note: the `regex` crate has no backreferences, so quote styles are
    // matched with explicit alternation instead of \1
    let re = Regex::new(r#"url\(\s*(?:'([^']+)'|"([^"]+)"|([^)'"\s][^)]*?))\s*\)"#).unwrap();
    re.captures_iter(css)
        .filter_map(|c| {
            c.get(1)
                .or_else(|| c.get(2))
                .or_else(|| c.get(3))
                .map(|m| m.as_str().to_string())
        })
        .collect()
}

pub fn base_href(tag: &str, page_url: &Url) -> Option<Url> {
    let re = Regex::new(r#"(?i)href\s*=\s*("([^"]*)"|'([^']*)')"#).unwrap();
    let c = re.captures(tag)?;
    let raw = c
        .get(2)
        .or_else(|| c.get(3))
        .map(|m| m.as_str().to_string())?;
    page_url.join(&raw).ok()
}

fn srcset_targets(val: &str) -> Vec<String> {
    if val.contains("data:") {
        return vec![]; // data URIs contain commas, so candidates can't be split
    }
    val.split(',')
        .filter_map(|cand| {
            cand.split_whitespace()
                .next()
                .map(|u| u.to_string())
                .filter(|u| !u.is_empty())
        })
        .collect()
}

pub async fn process(
    client: &reqwest::Client,
    cookies: &Arc<Mutex<Cookies>>,
    cfg: &Config,
    robots: Option<&Robots>,
    url: String,
    depth: u32,
) -> Item {
    let mut item = Item {
        final_url: url.clone(),
        hops: vec![],
        ok: false,
        error: None,
        is_page: false,
        rel: None,
        rec: None,
        bytes_len: 0,
        new: vec![],
    };

    if let Some(rb) = robots {
        if let Ok(u) = Url::parse(&url) {
            if !rb.allows(u.path()) {
                item.error = Some(format!("{url}: blocked by robots.txt"));
                return item;
            }
        }
    }

    let f = match fetch_once(client, cookies, &url).await {
        Ok(f) => f,
        Err(e) => {
            item.error = Some(format!("{url}: {e:#}"));
            return item;
        }
    };
    item.hops = f.hops.clone();
    item.final_url = f.final_url.to_string();
    item.bytes_len = f.body.len() as u64;

    if f.status >= 400 {
        item.error = Some(format!("{url}: HTTP {}", f.status));
        return item;
    }

    let ctype = f
        .headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_page = ctype.contains("text/html");
    let is_css = ctype.contains("text/css");
    item.is_page = is_page;

    let host = f.final_url.host_str().unwrap_or("").to_string();
    let host_dir = if host == cfg.primary_host {
        None
    } else {
        Some(format!("_{host}"))
    };

    let rel = mapper::local_rel(
        host_dir.as_deref(),
        &f.final_url,
        is_page,
        if is_page { None } else { mapper::mime_ext(&ctype) },
    );
    item.rel = Some(rel.clone());

    let path = cfg.out.join(&rel);
    if let Some(parent) = path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            item.error = Some(format!("{url}: mkdir failed: {e}"));
            return item;
        }
    }
    if let Err(e) = tokio::fs::write(&path, &f.body).await {
        item.error = Some(format!("{url}: write failed: {e}"));
        return item;
    }

    if is_page || is_css {
        let text = String::from_utf8_lossy(&f.body).to_string();
        let refs: Vec<Ref>;
        let mut base_tag = None;
        let resolve_base: Url = if is_page {
            let (r, bt) = html_refs(&text);
            refs = r;
            base_tag = bt;
            base_tag
                .as_deref()
                .and_then(|t| base_href(t, &f.final_url))
                .unwrap_or_else(|| f.final_url.clone())
        } else {
            refs = css_refs(&text)
                .into_iter()
                .map(|raw| Ref { attr: "cssurl".into(), raw })
                .collect();
            f.final_url.clone()
        };

        let mut new: Vec<(String, u32, bool)> = Vec::new();
        let mut consider = |raw: &str, pageish_hint: Option<bool>| {
            if let Some(u) = mapper::resolve_ref(&resolve_base, raw) {
                if !allowed(cfg, &u) {
                    return;
                }
                let pageish = pageish_hint.unwrap_or_else(|| mapper::looks_like_page(&u));
                let nd = if pageish { depth + 1 } else { depth };
                if pageish && nd > cfg.max_depth {
                    return;
                }
                new.push((u.to_string(), nd, pageish));
            }
        };

        for r in &refs {
            if r.attr == "srcset" {
                for t in srcset_targets(&r.raw) {
                    consider(&t, Some(false));
                }
            } else if r.attr == "cssurl" {
                consider(&r.raw, Some(false));
            } else {
                consider(&r.raw, None);
            }
        }
        item.new = new;

        item.rec = Some(PageRec {
            file: rel,
            final_url: f.final_url.to_string(),
            base_tag,
            is_css,
        });
    }

    item.ok = true;
    item
}

/// Run `work`, but give up on it (None) as soon as `stop` is set, so ABORT
/// does not have to wait for a slow or silent server.
pub async fn unless_stopped<T>(
    stop: &AtomicBool,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    let stopped = async {
        while !stop.load(Ordering::Relaxed) {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        out = work => Some(out),
        _ = stopped => None,
    }
}

/// Take the next URLs to fetch in parallel, never more pages than the
/// max-pages cap still allows. Empty only when nothing is left to do.
pub fn next_batch(st: &mut State, cfg: &Config) -> Vec<(String, u32, bool)> {
    let cap = cfg.max_pages.max(1); // the entry page is always fetched
    let mut pages = st.page_count;
    let mut batch = Vec::new();
    while batch.len() < cfg.concurrency.max(1) {
        let Some(&(_, _, pageish)) = st.queue.front() else { break };
        if pageish && pages >= cap {
            if st.page_count < cap {
                break; // wait: pages in this batch may still turn out not to be pages
            }
            st.queue.pop_front();
            st.pages_skipped += 1;
            continue;
        }
        pages += pageish as usize;
        batch.extend(st.queue.pop_front());
    }
    batch
}

pub async fn crawl(
    client: &reqwest::Client,
    cookies: &Arc<Mutex<Cookies>>,
    cfg: Arc<Config>,
    robots: Option<Robots>,
    st: &mut State,
) {
    let mut round = 0;
    loop {
        if cfg.stop.load(Ordering::Relaxed) {
            st.cancelled = true;
            report_line(&cfg, "CANCELLED - finishing up".into());
            break;
        }
        round += 1;
        if round > 10000 {
            eprintln!("stopping: round limit reached");
            break;
        }
        let batch = next_batch(st, &cfg);
        if batch.is_empty() {
            break;
        }
        let mut futs = Vec::with_capacity(batch.len());
        for (u, d, _p) in batch {
            futs.push(process(client, cookies, &cfg, robots.as_ref(), u, d));
        }
        let Some(items) = unless_stopped(&cfg.stop, futures::future::join_all(futs)).await else {
            continue; // the check at the top of the loop ends the crawl
        };
        for it in items {
            merge(st, it, &cfg);
        }
        if let Some(tx) = &cfg.report {
            let _ = tx.send(Event::Progress {
                pages: st.page_count,
                assets: st.asset_count,
                bytes: st.bytes,
            });
        }
    }
}

pub fn merge(st: &mut State, it: Item, cfg: &Config) {
    for hop in &it.hops {
        st.redirects.insert(hop.clone(), it.final_url.clone());
    }
    if !it.ok {
        let e = it.error.unwrap_or_else(|| "unknown error".into());
        report_line(cfg, format!("FAIL {e}"));
        st.failures.push(e);
        return;
    }
    if let Some(rel) = &it.rel {
        st.saved.insert(it.final_url.clone(), rel.clone());
    }
    st.bytes += it.bytes_len;
    let kind = if it.is_page { "PAGE" } else { "ASSET" };
    report_line(cfg, format!("{kind} {} -> {}", it.final_url, it.rel.clone().unwrap_or_default()));
    if it.is_page {
        st.page_count += 1;
    } else {
        st.asset_count += 1;
    }
    if let Some(rec) = it.rec {
        st.pages.push(rec);
    }
    for (u, d, pageish) in it.new {
        if !st.enqueued.insert(u.clone()) {
            continue;
        }
        if pageish && st.page_count >= cfg.max_pages {
            st.pages_skipped += 1;
            continue;
        }
        st.queue.push_back((u, d, pageish));
    }
}

pub fn new_state(out: PathBuf) -> State {
    State {
        out,
        queue: VecDeque::new(),
        enqueued: HashSet::new(),
        saved: HashMap::new(),
        redirects: HashMap::new(),
        pages: Vec::new(),
        failures: Vec::new(),
        page_count: 0,
        asset_count: 0,
        bytes: 0,
        pages_skipped: 0,
        cancelled: false,
    }
}

/// Special handling for the entry page: always save it at the root as index.html,
/// so the output folder has a single obvious entry point. The saved map and the
/// page record are repointed so every rewrite is computed from the new location.
pub fn pin_entry(st: &mut State, entry_final_url: &str) -> std::io::Result<()> {
    let Some(rel) = st.saved.get(entry_final_url).cloned() else {
        return Ok(());
    };
    if rel == "index.html" {
        return Ok(());
    }
    let body = std::fs::read(st.out.join(&rel))?;
    std::fs::write(st.out.join("index.html"), &body)?;
    std::fs::remove_file(st.out.join(&rel)).ok();
    st.saved.insert(entry_final_url.to_string(), "index.html".to_string());
    st.pages.retain(|rec| rec.file != "index.html"); // that content was just replaced
    for rec in &mut st.pages {
        if rec.final_url == entry_final_url {
            rec.file = "index.html".to_string();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(report: Option<std::sync::mpsc::Sender<Event>>) -> Config {
        Config {
            out: PathBuf::new(),
            primary_host: "site.test".into(),
            allowed_hosts: vec!["site.test".into()],
            include_paths: vec![],
            exclude_paths: vec![],
            max_depth: 4,
            max_pages: 500,
            concurrency: 4,
            report,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn cookies_follow_the_domain_attribute() {
        let url = |h: &str| Url::parse(&format!("https://{h}/")).unwrap();
        let sent = |c: &Cookies, h: &str| {
            c.headers_for(&url(h)).unwrap().get(COOKIE).map(|v| v.to_str().unwrap().to_string())
        };
        let mut c = Cookies::new("u=1", HeaderMap::new(), vec!["app.site.test".into()]);
        let mut set = HeaderMap::new();
        for v in ["host=a", "wide=b; Path=/; Domain=.Site.test", "bad=c; Domain=other.test"] {
            set.append(SET_COOKIE, HeaderValue::from_static(v));
        }
        c.absorb(&url("app.site.test"), &set);
        assert_eq!(sent(&c, "app.site.test").as_deref(), Some("host=a; u=1; wide=b"));
        assert_eq!(sent(&c, "cdn.site.test").as_deref(), Some("wide=b"));
        assert_eq!(sent(&c, "evilsite.test"), None);
        assert_eq!(sent(&c, "other.test"), None);

        // a rotated session replaces the value the user supplied
        let mut set = HeaderMap::new();
        set.append(SET_COOKIE, HeaderValue::from_static("u=2"));
        c.absorb(&url("app.site.test"), &set);
        assert_eq!(sent(&c, "app.site.test").as_deref(), Some("host=a; u=2; wide=b"));
    }

    /// The GUI log is fed by the channel only: every line, once, in order.
    #[test]
    fn report_channel_gets_every_line_once_in_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        let cfg = cfg(Some(tx));
        let sent: Vec<String> = (0..500).map(|i| format!("PAGE {i}")).collect();
        for l in &sent {
            report_line(&cfg, l.clone());
        }
        drop(cfg);
        let got: Vec<String> = rx
            .iter()
            .map(|e| match e {
                Event::Line(l) => l,
                _ => panic!("unexpected event"),
            })
            .collect();
        assert_eq!(got, sent);
    }
}
