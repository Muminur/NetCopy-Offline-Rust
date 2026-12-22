//! End-to-end CLI runs against a local site.
mod common;

use common::*;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);

fn demo_site() -> Server {
    Server::start(|r| match r.target.as_str() {
        "/" => Response::html(
            r#"<html><head><link rel="stylesheet" href="/css/style.css"></head>
<body><a href="/about.html">about</a> <a href="/docs/guide">guide</a>
<img src="/img/dot.png"></body></html>"#,
        ),
        "/about.html" => Response::html(r#"<a href="/">home</a>"#),
        "/docs/guide" => {
            Response::html(r#"<a href="/about.html">about</a><img src="/img/dot.png">"#)
        }
        "/css/style.css" => Response::ok("text/css", "body{background:url('/img/dot.png')}"),
        "/img/dot.png" => Response::ok("image/png", "not really a png"),
        _ => Response::not_found(),
    })
}

#[test]
fn cli_prints_each_line_once_and_mirrors_the_site() {
    let site = demo_site();
    let tmp = TempDir::new("mirror");
    let out = tmp.path().join("out");
    let o = run_bounded(offline_copy().arg(&site.base).arg("-o").arg(&out), LIMIT);
    let lines = stdout_lines(&o);
    assert!(o.status.success(), "{lines:#?}");

    let items: Vec<&String> =
        lines.iter().filter(|l| l.starts_with("PAGE ") || l.starts_with("ASSET ")).collect();
    let b = &site.base;
    let expected = [
        format!("PAGE {b}/ -> index.html"),
        format!("ASSET {b}/css/style.css -> css/style.css"),
        format!("PAGE {b}/about.html -> about.html"),
        format!("PAGE {b}/docs/guide -> docs/guide/index.html"),
        format!("ASSET {b}/img/dot.png -> img/dot.png"),
    ];
    assert_eq!(items, expected.iter().collect::<Vec<_>>(), "full output: {lines:#?}");

    // everything between the phase banners, i.e. nothing printed out of order
    let pos = |needle: &str| lines.iter().position(|l| l == needle).unwrap();
    assert!(pos("--- crawling ---") < pos(&expected[0]));
    assert!(pos(&expected[4]) < pos("--- rewriting links ---"));

    let read = |p: &str| std::fs::read_to_string(out.join(p)).unwrap();
    let index = read("index.html");
    assert!(index.contains(r#"href="css/style.css""#), "{index}");
    assert!(index.contains(r#"href="about.html""#), "{index}");
    assert!(index.contains(r#"href="docs/guide/index.html""#), "{index}");
    assert!(index.contains(r#"src="img/dot.png""#), "{index}");
    let guide = read("docs/guide/index.html");
    assert!(guide.contains(r#"href="../../about.html""#), "{guide}");
    assert!(read("css/style.css").contains("url(../img/dot.png)"));
    assert!(read("_offline-copy-report.txt").contains("pages: 3"));
}

#[test]
fn quiet_cli_prints_no_page_lines() {
    let site = demo_site();
    let tmp = TempDir::new("quiet");
    let out = tmp.path().join("out");
    let o = run_bounded(offline_copy().arg(&site.base).arg("-q").arg("-o").arg(&out), LIMIT);
    assert!(o.status.success());
    assert_eq!(stdout_lines(&o), Vec::<String>::new());
    assert!(out.join("about.html").exists());
}
/// Mirror `site` from `entry` and return a reader for the saved files.
fn mirror(site: &Server, entry: &str, extra: &[&str], tmp: &TempDir) -> impl Fn(&str) -> String {
    let out = tmp.path().join("out");
    let o = run_bounded(
        offline_copy().arg(format!("{}{entry}", site.base)).args(extra).arg("-o").arg(&out),
        LIMIT,
    );
    assert!(o.status.success(), "{o:?}");
    move |p| std::fs::read_to_string(out.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"))
}

#[track_caller]
fn assert_has(text: &str, needles: &[&str]) {
    for n in needles {
        assert!(text.contains(n), "missing {n}\nin {text}");
    }
}

#[test]
fn links_to_unsaved_pages_point_at_the_live_site() {
    let site = Server::start(|r| match r.target.as_str() {
        "/robots.txt" => Response::ok("text/plain", "User-agent: *\nDisallow: /private/"),
        "/" => Response::html(
            r##"<a href="/private/secret.html">robots</a>
<a href="missing.html?a=1&amp;b=2#frag">404</a>
<a href="/level1">ok</a>
<a href="https://other.invalid/x">off-host</a>
<img src="//cdn.invalid/a.png">
<img srcset="/gone.png 1x, /dot.png 2x">
<img srcset="data:image/png;base64,AAAA 1x">
<a href="#here">anchor</a> <a href="mailto:a@b.c">mail</a>
<script>var data="/x"; el.src="/y";</script> prose href="/z"
<link rel="stylesheet" href="/s.css">"##,
        ),
        "/level1" => Response::html(r#"<a href="level2">too deep</a>"#),
        "/dot.png" => Response::ok("image/png", "x"),
        "/s.css" => Response::ok("text/css", "a{background:url(gone.png)}b{background:url(#id)}"),
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("unsaved");
    let read = mirror(&site, "/", &["-m", "1"], &tmp);
    let b = &site.base;
    let index = read("index.html");
    assert_has(
        &index,
        &[
            &format!(r#"href="{b}/private/secret.html""#),
            &format!(r#"href="{b}/missing.html?a=1&amp;b=2#frag""#),
            r#"href="level1/index.html""#,
            r#"href="https://other.invalid/x""#,
            r#"src="http://cdn.invalid/a.png""#,
            &format!(r#"srcset="{b}/gone.png 1x, dot.png 2x""#),
            r#"srcset="data:image/png;base64,AAAA 1x""#,
            r##"href="#here""##,
            r#"href="mailto:a@b.c""#,
            r#"var data="/x"; el.src="/y";"#,
            r#"prose href="/z""#,
        ],
    );
    assert_has(&read("level1/index.html"), &[&format!(r#"href="{b}/level2""#)]);
    assert_has(&read("s.css"), &[&format!("url({b}/gone.png)"), "url(#id)"]);
}

#[test]
fn saved_links_keep_anchors_and_survive_odd_names() {
    let site = Server::start(|r| match r.target.as_str() {
        "/" => Response::html(
            r#"<a href="/about.html#team">a</a> <a HREF = '/it%27s%20%231.html'>b</a>
<a href="/sub/based.html">c</a>"#,
        ),
        "/about.html" | "/it%27s%20%231.html" => Response::html("<p>hi</p>"),
        "/sub/based.html" => Response::html(
            r#"<head><base href="/assets/"></head><img src="pic.png"><a href="nope.html">n</a>"#,
        ),
        "/assets/pic.png" => Response::ok("image/png", "x"),
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("odd");
    let read = mirror(&site, "/", &[], &tmp);
    assert_has(
        &read("index.html"),
        &[r#"href="about.html#team""#, "HREF = 'it%27s%20%231.html'"],
    );
    read("it's #1.html");
    let based = read("sub/based.html");
    assert_has(
        &based,
        &[r#"src="../assets/pic.png""#, &format!(r#"href="{}/assets/nope.html""#, site.base)],
    );
    assert!(!based.contains("<base"), "{based}");
}

/// The entry page moves to the root, so one link's new text can equal another
/// link's old text; each must still be rewritten exactly once.
#[test]
fn rewritten_links_are_not_rewritten_again() {
    let site = Server::start(|r| match r.target.as_str() {
        "/docs/start.html" => {
            Response::html(r#"<a href="/a.html">root</a> <a href="a.html">docs</a>"#)
        }
        "/a.html" => Response::html("root a"),
        "/docs/a.html" => Response::html("docs a"),
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("chain");
    let read = mirror(&site, "/docs/start.html", &[], &tmp);
    assert_has(
        &read("index.html"),
        &[r#"<a href="a.html">root</a>"#, r#"<a href="docs/a.html">docs</a>"#],
    );
}
fn page_farm() -> Server {
    Server::start(|r| {
        let links: String = (0..30).map(|i| format!(r#"<a href="/p{i}.html">x</a>"#)).collect();
        match r.target.as_str() {
            "/robots.txt" => Response::not_found(),
            "/pic.png" => Response::ok("image/png", "x"),
            _ => Response::html(&format!(r#"{links}<img src="/pic.png">"#)),
        }
    })
}

#[test]
fn max_pages_is_a_hard_cap() {
    for delay in ["0", "1"] {
        let site = page_farm();
        let tmp = TempDir::new("cap");
        let args = ["--max-pages", "6", "--delay", delay];
        let read = mirror(&site, "/", &args, &tmp);
        let pages = site.requests().iter().filter(|r| r.target.ends_with(".html")).count() + 1;
        assert_eq!(pages, 6, "delay {delay}");
        assert_has(&read("_offline-copy-report.txt"), &["pages: 6 (skipped 25)", "assets: 1"]);
        // links to the skipped pages lead to the live site
        assert_has(&read("index.html"), &[&format!(r#"href="{}/p29.html""#, site.base)]);
    }
}

#[test]
fn zero_concurrency_with_a_delay_still_finishes() {
    let site = demo_site();
    let tmp = TempDir::new("conc0");
    let read = mirror(&site, "/", &["--concurrency", "0", "--delay", "1"], &tmp);
    assert_has(&read("_offline-copy-report.txt"), &["pages: 3"]);
}

#[test]
fn robots_group_with_several_user_agents_applies() {
    let site = Server::start(|r| match r.target.as_str() {
        "/robots.txt" => Response::ok(
            "text/plain",
            "User-agent: *\nUser-agent: somebot\nDisallow: /private\n\n\
             User-agent: otherbot\nDisallow: /open\n",
        ),
        "/" => Response::html(r#"<a href="/private/a">a</a><a href="/open/b">b</a>"#),
        _ => Response::html("x"),
    });
    let tmp = TempDir::new("robots");
    let _ = mirror(&site, "/", &[], &tmp);
    let asked: Vec<String> = site.requests().into_iter().map(|r| r.target).collect();
    assert_eq!(asked, ["/robots.txt", "/", "/open/b"]);
}
/// "/" and "/index.html" are two URLs but one file.
#[test]
fn a_file_reached_through_two_urls_is_rewritten_once() {
    for entry in ["/", "/docs/start.html"] {
        let site = Server::start(|r| match r.target.as_str() {
            "/" | "/index.html" => Response::html(
                r#"<a href="/index.html">home</a> <a href="/docs/">docs</a>"#,
            ),
            "/docs/" => Response::html("docs"),
            "/docs/start.html" => {
                Response::html(r#"<a href="/">home</a> <a href="next/">next</a>"#)
            }
            "/docs/next/" => Response::html("next"),
            _ => Response::not_found(),
        });
        let tmp = TempDir::new("twice");
        let read = mirror(&site, entry, &[], &tmp);
        let link = if entry == "/" { "docs/index.html" } else { "docs/next/index.html" };
        assert_has(&read("index.html"), &[&format!(r#"href="{link}""#)]);
    }
}