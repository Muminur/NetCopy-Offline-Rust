//! Stand-in for yt-dlp used by the tests (cargo builds examples for `cargo
//! test`). The behaviour is picked by a word in the URL, the last argument.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("fake");
        return;
    }
    if args.first().map(String::as_str) == Some("heartbeat") {
        return heartbeat(Path::new(&args[1]));
    }
    let after = |name: &str, skip: usize| {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + skip)).cloned()
    };
    let url = args.last().cloned().unwrap_or_default();
    let dest = PathBuf::from(
        after("-o", 1)
            .expect("-o")
            .replace("%(title).100B.%(ext)s", "clip.mp4")
            .replace("%%", "%"),
    );
    let report_path = |p: &Path| {
        if let Some(f) = after("--print-to-file", 2) {
            std::fs::write(f.replace("%%", "%"), format!("{}\n", p.display())).unwrap();
        }
    };

    let mut out = std::io::stdout().lock();
    if url.contains("flood") {
        // progress with bare carriage returns, as without --newline
        for pct in ["10.0", "20.0", "30.0"] {
            write!(out, "\r[download]  {pct}% of 1.00MiB").unwrap();
        }
        // not UTF-8: yt-dlp writes the ANSI code page when piped
        out.write_all(b"\n[info] caf\xe9\n").unwrap();
        eprintln!("WARNING: something minor");
        // far more than any pipe buffer, on both streams
        let filler = format!("[debug] {}\n", "x".repeat(120));
        for _ in 0..8192 {
            out.write_all(filler.as_bytes()).unwrap();
            eprint!("{filler}");
        }
        for pct in ["60.0", "100.0"] {
            writeln!(out, "[download]  {pct}% of 1.00MiB").unwrap();
        }
        std::fs::write(&dest, "video").unwrap();
        report_path(&dest);
    } else if url.contains("hang") {
        if url.contains("partial") {
            std::fs::write(dest.with_file_name("clip.mp4.part"), "half a video").unwrap();
        }
        // the standalone yt-dlp.exe runs its real work in a child process
        let beat = dest.with_file_name("heartbeat.txt");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("heartbeat")
            .arg(&beat)
            .spawn()
            .unwrap();
        let _ = child.wait();
    } else if url.contains("audio") {
        // like yt-dlp: a video of the same name counts as the download, is
        // converted, and is then deleted as the intermediate file
        let _ = std::fs::remove_file(dest.with_extension("webm"));
        let mp3 = dest.with_extension("mp3");
        std::fs::write(&mp3, "new audio").unwrap();
        report_path(&mp3);
    } else if url.contains("playlist") {
        writeln!(out, "[download] Downloading playlist: Some list").unwrap();
        if after("--playlist-items", 1).as_deref() != Some("0") {
            std::fs::write(&dest, "first video of many").unwrap();
            report_path(&dest);
        }
    } else if url.contains("fail") {
        std::fs::write(dest.with_extension("f137.mp4"), "leftover").unwrap();
        eprintln!("ERROR: no such video");
        std::process::exit(1);
    } else if url.contains("skip") {
        writeln!(out, "[download] {} has already been downloaded", dest.display()).unwrap();
        report_path(&dest);
    } else if url.contains("args") {
        writeln!(out, "[download] args {}", args.join(" ")).unwrap();
        std::fs::write(&dest, "video").unwrap();
    }
}

/// Silent, but leaves proof of life in a file. Gives up after a minute.
fn heartbeat(file: &Path) {
    for i in 0..1200 {
        let _ = std::fs::write(file, i.to_string());
        std::thread::sleep(Duration::from_millis(50));
    }
}