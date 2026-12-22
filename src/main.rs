mod capture;
mod crawler;
mod gui;
mod icon;
mod mapper;
mod pipeline;
mod rewrite;
mod theme;
mod videos;

use anyhow::{bail, Result};
use clap::Parser;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Mirror a website into a self-contained offline copy.
///
/// Run without arguments to open the graphical interface.
#[derive(Parser, Debug)]
#[command(name = "offline-copy", version)]
struct Args {
    /// Entry URL (token or plain)
    url: String,
    /// Output directory (default: ./offline-<host>)
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Extra cookies, "name=value; name2=value2"
    #[arg(short, long)]
    cookie: Option<String>,
    /// Extra request header, "Name: value" (repeatable)
    #[arg(short = 'H', long = "header")]
    headers: Vec<String>,
    /// Treat this host as part of the site (repeatable, for CDN assets)
    #[arg(long = "include-host")]
    include_hosts: Vec<String>,
    /// Only crawl URLs whose path contains this substring (repeatable)
    #[arg(long = "include-path")]
    include_paths: Vec<String>,
    /// Skip URLs whose path contains this substring (repeatable)
    #[arg(long = "exclude-path")]
    exclude_paths: Vec<String>,
    /// Maximum link depth for pages
    #[arg(short, long, default_value_t = 4)]
    max_depth: u32,
    /// Safety cap on number of pages crawled
    #[arg(long, default_value_t = 500)]
    max_pages: usize,
    /// Parallel requests
    #[arg(long, default_value_t = 4)]
    concurrency: usize,
    /// Delay before each request, milliseconds (politeness)
    #[arg(long, default_value_t = 0)]
    delay: u64,
    /// Ignore robots.txt (default: respect it)
    #[arg(long)]
    ignore_robots: bool,
    /// Download Vimeo/YouTube embeds via yt-dlp and swap them for local players
    #[arg(long)]
    with_videos: bool,
    /// Cap the number of videos downloaded
    #[arg(long)]
    max_videos: Option<usize>,
    /// Path to ffmpeg (default: auto-detect on PATH)
    #[arg(long)]
    ffmpeg: Option<String>,
    /// User agent
    #[arg(short, long, default_value = "Mozilla/5.0 (compatible; offline-copy/0.1)")]
    user_agent: String,
    /// Only print errors and the final summary
    #[arg(short, long)]
    quiet: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() <= 1 {
        // GUI mode (double-click or plain `offline-copy`)
        if let Err(e) = gui::launch() {
            eprintln!("GUI failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start async runtime");
    if let Err(e) = rt.block_on(cli_run()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn cli_run() -> Result<()> {
    let args = Args::parse();
    let params = pipeline::Params {
        url: args.url.clone(),
        out: args.output.clone(),
        cookie: args.cookie.clone(),
        headers: args.headers.clone(),
        include_hosts: args.include_hosts.clone(),
        include_paths: args.include_paths.clone(),
        exclude_paths: args.exclude_paths.clone(),
        max_depth: args.max_depth,
        max_pages: args.max_pages,
        concurrency: args.concurrency,
        delay: args.delay,
        ignore_robots: args.ignore_robots,
        user_agent: args.user_agent.clone(),
        with_videos: args.with_videos,
        max_videos: args.max_videos,
        ffmpeg: args.ffmpeg.clone(),
        quiet: args.quiet,
    };

    // live CLI output: pipeline events -> stdout (unless quiet)
    let (tx, rx) = std::sync::mpsc::channel::<crawler::Event>();
    let printer = if !args.quiet {
        Some(std::thread::spawn(move || {
            for ev in rx {
                match ev {
                    crawler::Event::Line(s) => println!("{s}"),
                    crawler::Event::Phase(p) => println!("--- {p} ---"),
                    crawler::Event::Progress { .. } => {}
                    crawler::Event::Cookies { .. } => {}
                    crawler::Event::CaptureDone(_) => {}
                    crawler::Event::DownloadDone(_) => {}
                    crawler::Event::Finished(text) => match text {
                        Ok(t) => {
                            println!();
                            println!("==== offline copy complete ====");
                            println!("{t}");
                        }
                        Err(e) => println!("RUN FAILED: {e}"),
                    },
                }
            }
        }))
    } else {
        None
    };

    let summary = pipeline::run(
        params,
        if args.quiet { None } else { Some(tx) },
        Arc::new(AtomicBool::new(false)),
    )
    .await;
    if let Some(printer) = printer {
        let _ = printer.join();
    }

    let summary = summary?;
    if args.quiet && !summary.failures.is_empty() {
        println!(
            "done with {} failures (see {})",
            summary.failures.len(),
            summary.output.join("_offline-copy-report.txt").display()
        );
    }
    if summary.cancelled {
        bail!("cancelled - partial copy kept in {}", summary.output.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn short_c_is_the_cookie_flag() {
        let a = Args::try_parse_from(["offline-copy", "http://x/", "-c", "a=1"]).unwrap();
        assert_eq!(a.cookie.as_deref(), Some("a=1"));
        assert_eq!(a.concurrency, 4);
    }
}
