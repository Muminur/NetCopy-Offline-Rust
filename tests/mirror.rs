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