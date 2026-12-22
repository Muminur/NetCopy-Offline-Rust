use percent_encoding::percent_decode_str;
use url::Url;

/// Longest file or folder name kept as is, in UTF-16 units (NTFS allows 255).
const MAX_NAME: usize = 200;

const RESERVED: [&str; 24] = [
    "CONIN$", "CONOUT$",
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn sanitize_segment(s: &str) -> String {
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
    // "aux.js" is as much a device name as "aux"
    let stem = out.find('.').unwrap_or(out.len());
    if RESERVED.iter().any(|r| out[..stem].trim_end().eq_ignore_ascii_case(r)) {
        out.insert_str(stem, "_f");
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

/// Shorten an over-long name, keeping its extension; a hash of the full name
/// keeps different names different.
fn shorten(name: &str) -> String {
    if name.encode_utf16().count() <= MAX_NAME {
        return name.to_string();
    }
    let ext = match name.rsplit_once('.') {
        Some((_, e)) if e.len() <= 10 => format!(".{e}"),
        _ => String::new(),
    };
    // FNV-1a: stable across runs and compiler versions
    let hash = name
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let head: String = name.chars().take(80).collect();
    format!("{head}~{hash:016x}{ext}")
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
    let path = path.split('/').map(shorten).collect::<Vec<_>>().join("/");
    match host_dir {
        Some(h) => format!("{}/{path}", sanitize_segment(h)),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(path: &str, html: bool) -> String {
        let u = Url::parse(&format!("http://site.test{path}")).unwrap();
        local_rel(None, &u, html, None)
    }

    #[track_caller]
    fn assert_safe(rel: &str) {
        assert!(!rel.starts_with('/'), "{rel}");
        for seg in rel.split('/') {
            assert!(!seg.is_empty() && seg != "." && seg != "..", "{rel}");
            assert!(!seg.ends_with(['.', ' ']), "{rel}");
            assert!(!seg.contains(['\\', ':', '<', '>', '"', '|', '?', '*']), "{rel}");
            assert!(!seg.chars().any(|c| c.is_control()), "{rel:?}");
            let stem = seg.split('.').next().unwrap().trim_end();
            assert!(!RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)), "{rel}");
            assert!(seg.encode_utf16().count() <= 255, "{} units", seg.encode_utf16().count());
        }
        // and what Windows makes of it stays below the output folder
        let joined = std::path::Path::new(r"C:\out").join(rel);
        assert!(std::path::absolute(&joined).unwrap().starts_with(r"C:\out"), "{rel}");
    }

    #[test]
    fn hostile_paths_stay_inside_the_output_folder() {
        for p in [
            "/../../etc/passwd",
            "/%2e%2e/%2e%2e/x",
            "/..%2f..%2f..%2fx.html",
            "/a/..%2F..%2F..%2FWindows/evil.dll",
            "/..%5c..%5cx.exe",
            "/%5c%5cserver%5cshare%5cx",
            "/C:/Windows/x.dll",
            "/C%3A%5CWindows%5Cx.dll",
            "/%2FC%3A%2Fx",
            "/.%20/..%20/.%20./x",
            "/file.txt:stream",
            "/file.txt%3A%3A$DATA",
            "/nul%00byte.html",
            "/tab%09%0d%0a.html",
            "/trailing./dots.../x. ",
            "/...%2f.../x",
            "/?../../x",
            "/x.html?..%2f..%2fy",
        ] {
            assert_safe(&rel(p, true));
            assert_safe(&rel(p, false));
        }
    }

    #[test]
    fn device_names_are_renamed_even_with_an_extension() {
        assert_eq!(rel("/aux.js", false), "aux_f.js");
        assert_eq!(rel("/a/NUL.tar.gz", false), "a/NUL_f.tar.gz");
        assert_eq!(rel("/con/", true), "con_f/index.html");
        for p in ["/com1.html", "/lpt9.x.png", "/con%20.txt", "/prn", "/aux/b.css"] {
            assert_safe(&rel(p, false));
        }
        assert_eq!(rel("/console.js", false), "console.js");
    }

    #[test]
    fn long_names_are_shortened_without_losing_the_extension_or_colliding() {
        let long = "x".repeat(400);
        let wide = "%F0%9F%8E%AC".repeat(150); // 2 UTF-16 units each
        for p in [
            format!("/{long}.pdf"),
            format!("/{wide}.pdf"),
            format!("/a.pdf?q={long}"),
            format!("/{long}/b.pdf"),
        ] {
            let r = rel(&p, false);
            assert_safe(&r);
            assert!(r.ends_with(".pdf"), "{r}");
        }
        assert_safe(&rel(&format!("/dir/?q={long}"), true));
        assert_safe(&rel(&format!("/page?q={long}"), true));
        assert_ne!(rel(&format!("/{long}1.pdf"), false), rel(&format!("/{long}2.pdf"), false));
        // ordinary names are untouched
        assert_eq!(rel("/a/b.png?v=1.2", false), "a/b_v_1.2.png");
    }

    #[test]
    fn ipv6_host_folder_is_a_legal_name() {
        let u = Url::parse("http://[::1]/a.png").unwrap();
        assert_safe(&local_rel(Some("_[::1]"), &u, false, None));
    }
}