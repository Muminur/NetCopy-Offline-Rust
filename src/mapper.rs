use percent_encoding::percent_decode_str;
use url::Url;

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn sanitize_segment(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    if RESERVED.iter().any(|r| out.eq_ignore_ascii_case(r)) {
        out.push_str("_f");
    }
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect();
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

fn sanitize_query(q: &str) -> String {
    q.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn prefixed(host_dir: Option<&str>, path: String) -> String {
    match host_dir {
        Some(h) => format!("{h}/{path}"),
        None => path,
    }
}

fn join_file(parts: &[String], file: &str) -> String {
    let mut s = parts.join("/");
    if !s.is_empty() {
        s.push('/');
    }
    s.push_str(file);
    s
}

/// Map a URL to a posix-style relative path under the output root.
/// `host_dir` is None for the primary host, Some("_<host>") for extra hosts.
/// `mime_ext` is derived from Content-Type for assets whose path lacks an extension.
pub fn local_rel(host_dir: Option<&str>, u: &Url, html: bool, mime_ext: Option<&str>) -> String {
    let decoded = percent_decode_str(u.path()).decode_utf8_lossy().to_string();
    let qslug = u.query().map(sanitize_query);
    let mut parts: Vec<String> = decoded
        .split('/')
        .filter(|s| !s.is_empty())
        .map(sanitize_segment)
        .collect();
    let dir_style = decoded.is_empty() || decoded.ends_with('/');

    if dir_style {
        if let (Some(q), Some(last)) = (&qslug, parts.last_mut()) {
            last.push('_');
            last.push_str(q);
        }
        return prefixed(host_dir, join_file(&parts, "index.html"));
    }

    let file = parts.pop().unwrap_or_default();
    let has_ext = std::path::Path::new(&file).extension().is_some();

    let full = if has_ext {
        match &qslug {
            Some(q) => {
                let (stem, ext) = file.rsplit_once('.').unwrap();
                format!("{stem}_{q}.{ext}")
            }
            None => file,
        }
    } else if html {
        // extensionless page: "<x>" -> "<x>/index.html" so relative links keep working
        let mut name = file;
        if let Some(q) = &qslug {
            name.push('_');
            name.push_str(q);
        }
        parts.push(name);
        return prefixed(host_dir, join_file(&parts, "index.html"));
    } else {
        let e = mime_ext.unwrap_or("bin");
        match &qslug {
            Some(q) => format!("{file}_{q}.{e}"),
            None => format!("{file}.{e}"),
        }
    };

    prefixed(host_dir, join_file(&parts, &full))
}

/// Lexical relative link from one file to another (both posix-style relative
/// paths), percent-encoded for use in HTML attributes and CSS url().
pub fn relative_link(from_file: &str, to_file: &str) -> String {
    let from_dir: Vec<&str> = match from_file.rsplit_once('/') {
        Some((d, _)) => d.split('/').filter(|s| !s.is_empty()).collect(),
        None => vec![],
    };
    let to: Vec<&str> = to_file.split('/').filter(|s| !s.is_empty()).collect();
    let common = from_dir
        .iter()
        .zip(to.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let ups = from_dir.len() - common;
    let mut out: Vec<&str> = Vec::with_capacity(ups + to.len() - common);
    for _ in 0..ups {
        out.push("..");
    }
    out.extend_from_slice(&to[common..]);
    if out.is_empty() {
        encode_path(to.last().copied().unwrap_or("index.html"))
    } else {
        encode_path(&out.join("/"))
    }
}

/// Escape the characters that end a path or a quoted value. Non-ASCII stays
/// readable; browsers handle it.
fn encode_path(p: &str) -> String {
    let mut s = String::with_capacity(p.len());
    for c in p.chars() {
        if c.is_ascii_control() || " \"#%&'(),;<>?`".contains(c) {
            s.push_str(&format!("%{:02X}", c as u32));
        } else {
            s.push(c);
        }
    }
    s
}

/// Resolve a raw reference against a base URL, filtering out non-mirrorable schemes.
pub fn resolve_ref(base: &Url, raw: &str) -> Option<Url> {
    let r = raw.trim();
    if r.is_empty()
        || r.starts_with('#')
        || r.starts_with("data:")
        || r.starts_with("mailto:")
        || r.starts_with("tel:")
        || r.starts_with("javascript:")
        || r.starts_with("blob:")
    {
        return None;
    }
    // HTML attribute values escape & as &amp;; browsers request the decoded
    // form, so resolve that (needle replacement keeps the raw form untouched).
    let r = r.replace("&amp;", "&");
    let mut u = base.join(&r).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    u.set_fragment(None);
    Some(u)
}

pub fn looks_like_page(u: &Url) -> bool {
    let p = u.path();
    let last = p.rsplit('/').next().unwrap_or("");
    if last.is_empty() {
        return true;
    }
    match std::path::Path::new(last)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
    {
        None => true,
        Some(e) => matches!(
            e.as_str(),
            "html" | "htm" | "xhtml" | "php" | "asp" | "aspx" | "jsp" | "cgi" | "cfm" | "shtml"
                | "ashx"
        ),
    }
}

pub fn mime_ext(ctype: &str) -> Option<&'static str> {
    let c = ctype.split(';').next().unwrap_or("").trim();
    Some(match c {
        "application/pdf" => "pdf",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "text/plain" => "txt",
        "text/css" => "css",
        "application/zip" => "zip",
        "application/json" => "json",
        "application/wasm" => "wasm",
        "font/woff2" => "woff2",
        "font/woff" => "woff",
        _ => return None,
    })
}
