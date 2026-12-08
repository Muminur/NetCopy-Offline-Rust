use regex::Regex;
use url::Url;

use crate::crawler::State;
use crate::mapper;

fn target_rel(st: &State, from_file: &str, base: &Url, raw: &str) -> Option<String> {
    let u = mapper::resolve_ref(base, raw)?;
    let final_u = st
        .redirects
        .get(u.as_str())
        .cloned()
        .unwrap_or_else(|| u.to_string());
    match st.saved.get(&final_u) {
        Some(saved) => Some(mapper::relative_link(from_file, saved)),
        None => {
            if std::env::var("OFFLINE_COPY_DEBUG").is_ok() {
                eprintln!("DBG no saved for {final_u} (from {raw})");
            }
            None
        }
    }
}

fn rewrite_srcset(st: &State, from_file: &str, base: &Url, val: &str) -> String {
    let parts: Vec<String> = val
        .split(',')
        .map(|cand| {
            let cand = cand.trim();
            let mut toks = cand.split_whitespace();
            match toks.next() {
                Some(u) => {
                    let rest: String = {
                        let r: Vec<&str> = toks.collect();
                        if r.is_empty() {
                            String::new()
                        } else {
                            format!(" {}", r.join(" "))
                        }
                    };
                    match target_rel(st, from_file, base, u) {
                        Some(rel) => format!("{rel}{rest}"),
                        None => cand.to_string(),
                    }
                }
                None => String::new(),
            }
        })
        .collect();
    parts.join(", ")
}

/// Phase 2: rewrite every saved HTML/CSS file so internal links point at the
/// local mirror. Files were saved unmodified, so needle replacement operates on
/// the exact original attribute text.
pub fn rewrite_all(st: &State) -> anyhow::Result<usize> {
    let debug = std::env::var("OFFLINE_COPY_DEBUG").is_ok();
    let mut changed = 0;
    for rec in &st.pages {
        let path = st.out.join(&rec.file);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                if debug {
                    eprintln!("DBG skip {}: {e}", rec.file);
                }
                continue;
            }
        };
        if debug {
            eprintln!(
                "DBG rec file={} refs={} css={}",
                rec.file,
                rec.refs.len(),
                rec.is_css
            );
        }
        let base = match Url::parse(&rec.final_url) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if debug && !rec.is_css {
            for r in rec.refs.iter().filter(|r| r.raw.contains("Playbooks")).take(2) {
                let res = target_rel(st, &rec.file, &base, &r.raw);
                let needle = format!("{}={}{}{}{}", r.attr, '=', r.quote, r.raw, r.quote);
                eprintln!(
                    "DBG attr={:?} quote={:?} raw={:?} needle={:?} res={:?} contains={}",
                    r.attr,
                    r.quote,
                    r.raw,
                    needle,
                    res,
                    text.contains(&needle)
                );
            }
        }
        let mut out = text.clone();

        if rec.is_css {
            let re =
                Regex::new(r#"url\(\s*(?:'([^']+)'|"([^"]+)"|([^)'"\s][^)]*?))\s*\)"#).unwrap();
            for c in re.captures_iter(&text) {
                let whole = c.get(0).unwrap().as_str();
                let raw = c
                    .get(1)
                    .or_else(|| c.get(2))
                    .or_else(|| c.get(3))
                    .unwrap()
                    .as_str();
                if let Some(rel) = target_rel(st, &rec.file, &base, raw) {
                    out = out.replace(whole, &format!("url({rel})"));
                }
            }
        } else {
            for r in &rec.refs {
                if r.attr == "srcset" {
                    let new_val = rewrite_srcset(st, &rec.file, &base, &r.raw);
                    if new_val != r.raw {
                        let needle = format!("{}={}{}{}", r.attr, r.quote, r.raw, r.quote);
                        let repl = format!("{}={}{}{}", r.attr, r.quote, new_val, r.quote);
                        out = out.replace(&needle, &repl);
                    }
                    continue;
                }
                if r.attr == "cssurl" {
                    continue;
                }
                if let Some(rel) = target_rel(st, &rec.file, &base, &r.raw) {
                    let needle = format!("{}={}{}{}", r.attr, r.quote, r.raw, r.quote);
                    let repl = format!("{}={}{}{}", r.attr, r.quote, rel, r.quote);
                    out = out.replace(&needle, &repl);
                }
            }
            if let Some(tag) = &rec.base_tag {
                out = out.replace(tag.as_str(), "");
            }
        }

        if out != text {
            std::fs::write(&path, out)?;
            changed += 1;
        }
    }
    Ok(changed)
}
