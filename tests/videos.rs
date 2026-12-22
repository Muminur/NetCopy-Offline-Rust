//! `--with-videos` through the real binary, with a fake yt-dlp on PATH.
mod common;

use common::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn install_fake_ytdlp(tmp: &Path) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let fake = exe.parent().unwrap().parent().unwrap().join("examples").join("fake_ytdlp.exe");
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(&fake, bin.join("yt-dlp.exe")).expect("run plain `cargo test`");
    bin
}

fn command(site: &Server, bin: &Path, out: &Path) -> Command {
    let mut cmd = offline_copy();
    cmd.env("PATH", bin).arg(&site.base).args(["--with-videos", "--ffmpeg", "ffmpeg", "-o"]);
    cmd.arg(out);
    cmd
}

fn site(id: &'static str) -> Server {
    Server::start(move |r| match r.target.as_str() {
        "/" => Response::html(&format!(
            r#"<p>x</p><iframe src="https://www.youtube.com/embed/{id}"></iframe>"#
        )),
        _ => Response::not_found(),
    })
}

#[test]
fn embed_progress_is_shown_and_the_iframe_is_swapped() {
    let tmp = TempDir::new("embed");
    let (bin, out) = (install_fake_ytdlp(tmp.path()), tmp.path().join("out"));
    let site = site("flood-0001");
    let o = run_bounded(&mut command(&site, &bin, &out), Duration::from_secs(60));
    let lines = stdout_lines(&o);
    let n = |l: &str| lines.iter().filter(|x| *x == l).count();
    assert_eq!(n("[download]  10.0% of 1.00MiB"), 1, "{lines:#?}");
    assert_eq!(n("[download]  100.0% of 1.00MiB"), 1, "{lines:#?}");
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(html.contains(r#"src="videos/01-youtube-flood-0001.mp4""#), "{html}");
    assert!(!html.contains("<iframe"), "{html}");
}

#[test]
fn killing_the_app_does_not_leave_the_downloader_running() {
    let tmp = TempDir::new("orphan");
    let (bin, out) = (install_fake_ytdlp(tmp.path()), tmp.path().join("out"));
    let site = site("hang-0001");
    let mut app = command(&site, &bin, &out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let beat = out.join("videos").join("heartbeat.txt");
    let t = Instant::now();
    while !beat.exists() {
        assert!(t.elapsed() < Duration::from_secs(30), "download never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    app.kill().unwrap();
    app.wait().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let a = std::fs::read_to_string(&beat).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(a, std::fs::read_to_string(&beat).unwrap(), "the downloader outlived the app");
}