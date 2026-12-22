use regex::{Captures, Regex};
use std::collections::HashMap;
use url::Url;

use crate::crawler::{base_href, State};
use crate::mapper;

/// Where a reference should point in the offline copy.
enum Target {
    /// saved: relative path inside the copy
    Local(String),
    /// not saved, and relative: the live URL, so it still works when online
    Online(String),
}

/// None means "leave the reference as it is".
fn target(st: &State, from_file: &str, base: &Url, raw: &str) -> Option<Target> {
    let u = mapper::resolve_ref(base, raw)?;
    let fragment = base
        .join(raw.trim())
        .ok()
        .and_then(|f| f.fragment().map(|f| format!("#{f}")))
        .unwrap_or_default();
    let final_u = st.redirects.get(u.as_str()).map_or(u.as_str(), String::as_str);
    if let Some(saved) = st.saved.get(final_u) {
        return Some(Target::Local(mapper::relative_link(from_file, saved) + &fragment));
    }
    if std::env::var("OFFLINE_COPY_DEBUG").is_ok() {
        eprintln!("DBG no saved for {final_u} (from {raw})");
    }
    if Url::parse(raw.trim()).is_ok() {
        return None; // already absolute
    }
    Some(Target::Online(format!("{u}{fragment}")))
}

/// New text for a plain attribute value. `online` allows live-site URLs.
fn rewrite_value(
    st: &State,
    from_file: &str,
    base: &Url,
    raw: &str,
    online: bool,
) -> Option<String> {
    match target(st, from_file, base, raw)? {
        Target::Local(rel) => Some(escape_attr(&rel)),
        Target::Online(url) if online => Some(escape_attr(&url)),
        Target::Online(_) => None,
    }
}

fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "%22").replace('\'', "%27")
}

fn rewrite_srcset(
    st: &State,
    from_file: &str,
    base: &Url,
    val: &str,
    online: bool,
) -> Option<String> {
    if val.contains("data:") {
        return None; // data URIs contain commas, so candidates can't be split
    }
    let parts: Vec<String> = val
        .split(',')
        .map(|cand| {
            let cand = cand.trim();
            let (u, rest) = cand.split_at(cand.find(char::is_whitespace).unwrap_or(cand.len()));
            match rewrite_value(st, from_file, base, u, online) {
                Some(new) => format!("{new}{rest}"),
                None => cand.to_string(),
            }
        })
        .collect();
    Some(parts.join(", "))
}

struct Patterns {
    attr: Regex,
    script: Regex,
    css_url: Regex,
}

impl Patterns {
    fn new() -> Self {
        Patterns {
            attr: Regex::new(
                r#"(?i)\b(href|src|poster|data|srcset)(\s*=\s*)(?:"([^"]*)"|'([^']*)')"#,
            )
            .unwrap(),
            script: Regex::new(r"(?is)<script\b[^>]*>(.*?)</script").unwrap(),
            css_url: Regex::new(r#"url\(\s*(?:'([^']+)'|"([^"]+)"|([^)'"\s][^)]*?))\s*\)"#)
                .unwrap(),
        }
    }
}

/// True if `pos` is inside a tag and on a genuine URL attribute. Scripts and
/// prose can contain look-alikes such as `var data="x"`, which must not be
/// turned into URLs.
fn is_url_attribute(html: &str, scripts: &[(usize, usize)], pos: usize, name: &str) -> bool {
    let head = &html[..pos];
    if head.ends_with(['-', ':', '.']) || scripts.iter().any(|(a, b)| (*a..*b).contains(&pos)) {
        return false;
    }
    let Some(open) = head.rfind('<') else { return false };
    if head.rfind('>').is_some_and(|close| close > open) {
        return false;
    }
    // `data` is a URL on <object> only
    !name.eq_ignore_ascii_case("data")
        || head[open..].to_ascii_lowercase().starts_with("<object")
}

fn rewrite_html(st: &State, re: &Patterns, file: &str, base: &Url, html: &str) -> String {
    let scripts: Vec<(usize, usize)> = re
        .script
        .captures_iter(html)
        .filter_map(|c| c.get(1).map(|m| (m.start(), m.end())))
        .collect();
    re.attr
        .replace_all(html, |c: &Captures| {
            let whole = c.get(0).unwrap();
            let (raw, quote) = match (c.get(3), c.get(4)) {
                (Some(m), _) => (m.as_str(), '"'),
                (_, Some(m)) => (m.as_str(), '\''),
                _ => return whole.as_str().to_string(),
            };
            let online = is_url_attribute(html, &scripts, whole.start(), &c[1]);
            let new = if c[1].eq_ignore_ascii_case("srcset") {
                rewrite_srcset(st, file, base, raw, online)
            } else {
                rewrite_value(st, file, base, raw, online)
            };
            match new {
                Some(new) => format!("{}{}{quote}{new}{quote}", &c[1], &c[2]),
                None => whole.as_str().to_string(),
            }
        })
        .into_owned()
}

fn rewrite_css(st: &State, re: &Patterns, file: &str, base: &Url, css: &str) -> String {
    re.css_url
        .replace_all(css, |c: &Captures| {
            let raw = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)).map_or("", |m| m.as_str());
            match target(st, file, base, raw) {
                Some(Target::Local(u) | Target::Online(u)) => {
                    // unquoted url() allows none of these literally
                    let u = u.replace('(', "%28").replace(')', "%29").replace('\'', "%27");
                    format!("url({u})")
                }
                None => c[0].to_string(),
            }
        })
        .into_owned()
}

/// Phase 2: rewrite every saved HTML/CSS file so links to saved files point at
/// the local mirror and relative links to anything else at the live site.
/// Each reference is replaced in place, exactly once.
pub fn rewrite_all(st: &State) -> anyhow::Result<usize> {
    let re = Patterns::new();
    let mut changed = 0;
    // several URLs can share one file ("/" and "/index.html"): a second pass
    // would misread links that are already local, so only the last writer counts
    let last: HashMap<&str, usize> =
        st.pages.iter().enumerate().map(|(i, rec)| (rec.file.as_str(), i)).collect();
    for (i, rec) in st.pages.iter().enumerate() {
        if last[rec.file.as_str()] != i {
            continue;
        }
        let path = st.out.join(&rec.file);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                if std::env::var("OFFLINE_COPY_DEBUG").is_ok() {
                    eprintln!("DBG skip {}: {e}", rec.file);
                }
                continue;
            }
        };
        let Ok(page_url) = Url::parse(&rec.final_url) else { continue };
        let out = if rec.is_css {
            rewrite_css(st, &re, &rec.file, &page_url, &text)
        } else if let Some(tag) = &rec.base_tag {
            // links are made relative to the file itself, so <base> has to go
            let base = base_href(tag, &page_url).unwrap_or(page_url);
            rewrite_html(st, &re, &rec.file, &base, &text.replace(tag.as_str(), ""))
        } else {
            rewrite_html(st, &re, &rec.file, &page_url, &text)
        };
        if out != text {
            std::fs::write(&path, out)?;
            changed += 1;
        }
    }
    Ok(changed)
}