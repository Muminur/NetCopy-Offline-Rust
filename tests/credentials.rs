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