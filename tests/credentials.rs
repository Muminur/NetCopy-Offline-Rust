//! Cookies and extra headers must only reach the hosts they are meant for.
mod common;

use common::*;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);
const SECRETS: [&str; 6] =
    ["-c", "session=user-secret", "-H", "Authorization: Bearer tok", "-H", "X-Key: k1"];

fn other_host() -> Server {
    Server::start_on("127.0.0.2", |_| {
        Response::ok("image/png", "x").with_header("Set-Cookie", "session=from-other-host")
    })
}

#[test]
fn a_redirect_to_another_host_gets_no_cookies_or_extra_headers() {
    let other = other_host();
    let target = format!("{}/stolen", other.base);
    let site = Server::start(move |r| match r.target.as_str() {
        "/" => Response::html(r#"<img src="/go"><a href="/next.html">n</a>"#)
            .with_header("Set-Cookie", "srv=site-secret; HttpOnly"),
        "/go" => Response::redirect(&target),
        "/next.html" => Response::html(r#"<a href="/last.html">l</a>"#),
        "/last.html" => Response::html("end"),
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("cred");
    let o = run_bounded(
        offline_copy().arg(&site.base).args(SECRETS).arg("-o").arg(tmp.path().join("o")),
        LIMIT,
    );
    assert!(o.status.success());

    let seen = other.requests();
    assert_eq!(seen.len(), 1, "the redirect itself is still followed");
    for h in ["cookie", "authorization", "x-key"] {
        assert_eq!(seen[0].header(h), None, "{h} leaked to the redirect target");
    }
    // the site keeps getting everything, untouched by the other host's cookie
    let last = site.requests().into_iter().find(|r| r.target == "/last.html").unwrap();
    assert_eq!(last.header("cookie"), Some("session=user-secret; srv=site-secret"));
    assert_eq!(last.header("authorization"), Some("Bearer tok"));
    assert_eq!(last.header("x-key"), Some("k1"));
}

#[test]
fn an_included_host_gets_the_users_cookies_but_not_the_sites_own() {
    let other = other_host();
    let img = format!(r#"<img src="{}/a.png">"#, other.base);
    let site = Server::start(move |r| match r.target.as_str() {
        "/" => Response::html(&img).with_header("Set-Cookie", "srv=site-secret"),
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("cdn");
    let o = run_bounded(
        offline_copy()
            .arg(&site.base)
            .args(SECRETS)
            .args(["--include-host", "127.0.0.2", "-o"])
            .arg(tmp.path().join("o")),
        LIMIT,
    );
    assert!(o.status.success());
    let seen = other.requests();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].header("cookie"), Some("session=user-secret"));
    assert_eq!(seen[0].header("authorization"), Some("Bearer tok"));
}

#[test]
fn a_token_link_still_logs_in_through_its_redirect() {
    let site = Server::start(|r| match r.target.as_str() {
        "/enter?t=abc" => {
            Response::redirect("/home").with_header("Set-Cookie", "session=ok; Path=/; HttpOnly")
        }
        "/home" if r.header("cookie") == Some("session=ok") => Response::html("members"),
        "/home" => Response { status: "403 Forbidden", headers: vec![], body: vec![] },
        _ => Response::not_found(),
    });
    let tmp = TempDir::new("token");
    let out = tmp.path().join("o");
    let o = run_bounded(
        offline_copy().arg(format!("{}/enter?t=abc", site.base)).arg("-o").arg(&out),
        LIMIT,
    );
    assert!(o.status.success());
    assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "members");
}
/// Run against made-up host names: the test server acts as the HTTP proxy, so
/// every request reaches it in absolute form ("http://host/path").
fn run_via_proxy(proxy: &Server, entry: &str, tmp: &TempDir) -> std::path::PathBuf {
    let out = tmp.path().join("o");
    let o = run_bounded(
        offline_copy()
            .env("HTTP_PROXY", &proxy.base)
            .env("http_proxy", &proxy.base)
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .arg(entry)
            .args(SECRETS)
            .arg("-o")
            .arg(&out),
        LIMIT,
    );
    assert!(o.status.success(), "{o:?}");
    out
}

#[test]
fn a_redirect_between_apex_and_www_stays_on_the_site() {
    for (from, to) in [("example.test", "www.example.test"), ("www.example.test", "example.test")] {
        let site = Server::start(move |r| {
            if r.target == format!("http://{from}/") {
                return Response::redirect(&format!("http://{to}/"));
            }
            match r.target.strip_prefix(&format!("http://{to}")) {
                Some("/") => Response::html(
                    r#"<a href="/two">2</a><img src="http://img.example.test/x.png">
<img src="/out">"#,
                ),
                Some("/two") => Response::html(r#"<a href="/three">3</a>"#),
                Some("/three") => Response::html("three"),
                Some("/out") => Response::redirect("http://api.example.test/y.png"),
                _ => Response::not_found(),
            }
        });
        let tmp = TempDir::new("www");
        run_via_proxy(&site, &format!("http://{from}/"), &tmp);
        let seen = site.requests();
        for path in ["/", "/two", "/three"] {
            let url = format!("http://{to}{path}");
            let r = seen.iter().find(|r| r.target == url);
            let r = r.unwrap_or_else(|| panic!("{url} was not crawled"));
            assert_eq!(r.header("cookie"), Some("session=user-secret"), "{url}");
            assert_eq!(r.header("authorization"), Some("Bearer tok"), "{url}");
        }
        // any other subdomain is still another host
        assert!(!seen.iter().any(|r| r.target.contains("//img.")), "img. crawled");
        let api = seen.iter().find(|r| r.target.contains("//api.")).expect("redirect followed");
        assert_eq!(api.header("cookie"), None);
        assert_eq!(api.header("authorization"), None);
    }
}

/// README: "the session established by its redirect is carried through the
/// entire crawl" - here with a hop over a login host and one onto www.
#[test]
fn a_token_session_is_carried_through_the_entire_crawl() {
    let site = Server::start(|r| {
        let cookie = r.header("cookie").unwrap_or("").to_string();
        let member = cookie.contains("site=ok") && !cookie.contains("sso=");
        match r.target.as_str() {
            "http://vault.test/enter?t=abc" => Response::redirect("http://login.test/check")
                .with_header("Set-Cookie", "entry=1; Path=/"),
            "http://login.test/check" => Response::redirect("http://www.vault.test/home")
                .with_header("Set-Cookie", "sso=1; HttpOnly"),
            "http://www.vault.test/home" if cookie.contains("site=") => {
                Response::html(r#"<a href="/a">a</a>"#)
            }
            "http://www.vault.test/home" => Response::redirect("http://www.vault.test/home")
                .with_header("Set-Cookie", "site=ok; Path=/; HttpOnly"),
            "http://www.vault.test/a" if member => Response::html(r#"<a href="/b">b</a>"#),
            "http://www.vault.test/b" if member => Response::html(r#"<img src="/c.png">"#),
            "http://www.vault.test/c.png" if member => Response::ok("image/png", "x"),
            _ => Response::not_found(),
        }
    });
    let tmp = TempDir::new("session");
    let out = run_via_proxy(&site, "http://vault.test/enter?t=abc", &tmp);
    let report = std::fs::read_to_string(out.join("_offline-copy-report.txt")).unwrap();
    assert!(report.contains("pages: 3") && report.contains("assets: 1"), "{report}");
    // the login host never saw the site's cookies, nor the user's
    let login = site.requests().into_iter().find(|r| r.target.contains("login.test")).unwrap();
    assert_eq!(login.header("cookie"), None);
}