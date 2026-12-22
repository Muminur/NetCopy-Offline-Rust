use anyhow::{bail, Result};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::crawler::{Event, State};
use crate::mapper;
use crate::procrun::{run_streamed, Outcome};

pub struct Embed {
    pub provider: &'static str,
    pub id: String,
    pub src: String,
    /// page URL of the first occurrence (used as yt-dlp referer)
    pub referer: String,
}

/// Every place an embed appears; one video can appear on several pages and
/// several times on the same page.
pub struct Occurrence {
    pub embed_index: usize,
    pub page_file: String,
}

/// Scan saved HTML for video embeds (Vimeo player / YouTube embed).
/// Returns the unique embeds (in first-seen order) and all their occurrences.
pub fn scan(st: &State) -> (Vec<Embed>, Vec<Occurrence>) {
    let vimeo = Regex::new(
        r#"<iframe[^>]+src="(https://player\.vimeo\.com/video/(\d+)[^"]*)"[^>]*>\s*</iframe>"#,
    )
    .unwrap();
    let youtube = Regex::new(
        r#"<iframe[^>]+src="(?:https://)?www\.youtube(?:-nocookie)?\.com/embed/([\w-]{6,20})[^"]*""#,
    )
    .unwrap();

    let mut embeds: Vec<Embed> = Vec::new();
    let mut occurrences: Vec<Occurrence> = Vec::new();
    let mut index_by_key: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();

    for rec in &st.pages {
        if rec.is_css {
            continue;
        }
        let text = match std::fs::read_to_string(st.out.join(&rec.file)) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let mut register = |provider: &'static str, id: String, src: String| {
            let key = format!("{provider}:{id}");
            let idx = match index_by_key.get(&key) {
                Some(i) => *i,
                None => {
                    let i = embeds.len();
                    index_by_key.insert(key, i);
                    embeds.push(Embed {
                        provider,
                        id,
                        src,
                        referer: rec.final_url.clone(),
                    });
                    i
                }
            };
            occurrences.push(Occurrence {
                embed_index: idx,
                page_file: rec.file.clone(),
            });
        };
        for c in vimeo.captures_iter(&text) {
            register("vimeo", c[2].to_string(), c[1].to_string());
        }
        for c in youtube.captures_iter(&text) {
            let id = c[1].to_string();
            register("youtube", id.clone(), format!("https://www.youtube.com/embed/{id}"));
        }
    }
    (embeds, occurrences)
}

/// Locate yt-dlp (standalone exe, or via python -m). Sync: cheap process probe.
pub fn find_ytdlp_sync() -> Option<Vec<String>> {
    let candidates: Vec<Vec<&str>> = vec![
        vec!["yt-dlp"],
        vec!["python", "-m", "yt_dlp"],
        vec!["py", "-m", "yt_dlp"],
    ];
    for cand in candidates {
        let mut cmd = std::process::Command::new(cand[0]);
        cmd.args(&cand[1..]);
        cmd.arg("--version");
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        if let Ok(status) = cmd.status() {
            if status.success() {
                return Some(cand.iter().map(|s| s.to_string()).collect());
            }
        }
    }
    None
}

/// yt-dlp needs ffmpeg to merge best-video + best-audio. Probe PATH; when
/// absent, the caller is warned and downloads may come out un-merged.
pub fn find_ffmpeg_sync() -> Option<String> {
    if let Ok(out) = std::process::Command::new("where").arg("ffmpeg").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = s.lines().next() {
                if !first.trim().is_empty() {
                    return Some(first.trim().to_string());
                }
            }
        }
    }
    // common install shims that may not be on this process's PATH
    let lad = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let probes = [
        PathBuf::from(&lad).join(r"Microsoft\WinGet\Links\ffmpeg.exe"),
        PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"),
        PathBuf::from(r"C:\Program Files\ffmpeg\bin\ffmpeg.exe"),
    ];
    for p in probes {
        if p.exists() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.arg("-version");
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    if let Ok(status) = cmd.status() {
        if status.success() {
            return Some("ffmpeg".to_string());
        }
    }
    None
}

/// Run yt-dlp, forwarding the lines worth showing. Returns its exit status and
/// last ERROR line, or None when cancelled.
fn run_ytdlp(
    cmd: &mut Command,
    stop: &AtomicBool,
    emit: &dyn Fn(String),
) -> std::io::Result<Option<(ExitStatus, String)>> {
    let mut last_error = String::new();
    let outcome = run_streamed(cmd, stop, |line| {
        if line.starts_with("ERROR:") {
            last_error = line.clone();
        }
        let interesting = line.starts_with("[download]")
            || line.starts_with("[Merger]")
            || line.starts_with("[ExtractAudio]")
            || line.starts_with("Destination:")
            || line.starts_with("WARNING")
            || line.starts_with("ERROR");
        if interesting {
            emit(line);
        }
    })?;
    Ok(match outcome {
        Outcome::Exited(status) => Some((status, last_error)),
        Outcome::Cancelled => None,
    })
}

/// A literal path for a yt-dlp option that takes an output template.
fn template_path(p: &Path) -> String {
    p.to_string_lossy().replace('%', "%%")
}

fn iframe_rewrite_regex(provider: &str, id: &str) -> Option<Regex> {
    match provider {
        "vimeo" => Some(
            Regex::new(&format!(
                r#"<iframe[^>]+src="[^"]*{}[^"]*"[^>]*>\s*</iframe>"#,
                id
            ))
            .unwrap(),
        ),
        "youtube" => Some(
            Regex::new(&format!(
                r#"<iframe[^>]+src="(?:https://)?www\.youtube(?:-nocookie)?\.com/embed/{}[^"]*"[^>]*>\s*</iframe>"#,
                id
            ))
            .unwrap(),
        ),
        _ => None,
    }
}

/// Download unique embeds with yt-dlp (best <=1080p, merged to mp4) and swap
/// every occurrence of each iframe on every page for a local <video> element.
/// Embeds that fail are left untouched.
pub async fn process(
    st: &State,
    ytdlp: Option<Vec<String>>, // default: auto-detect
    max_videos: Option<usize>,
    ffmpeg_arg: Option<String>,
    report: &Option<std::sync::mpsc::Sender<Event>>,
    stop_flag: Option<&AtomicBool>,
) -> Result<Vec<String>> {
    let emit = |line: String| {
        if let Some(tx) = report {
            let _ = tx.send(Event::Line(line));
        }
    };
    let (embeds, occurrences) = scan(st);
    if embeds.is_empty() {
        return Ok(vec![]);
    }
    emit(format!("found {} video embed(s)", embeds.len()));

    let Some(prog) = ytdlp.or_else(find_ytdlp_sync) else {
        let mut warnings = vec![];
        for e in &embeds {
            warnings.push(format!("embed left as-is (yt-dlp not found): {} {}", e.provider, e.id));
        }
        return Ok(warnings);
    };

    let cap = max_videos.unwrap_or(usize::MAX);
    let mut warnings = Vec::new();
    let mut done = 0usize;
    let mut saved = 0usize;
    let never = AtomicBool::new(false);
    let stop = stop_flag.unwrap_or(&never);

    let ffmpeg = match ffmpeg_arg {
        Some(f) => Some(f),
        None => find_ffmpeg_sync(),
    };
    if ffmpeg.is_none() {
        let w = "ffmpeg not found - pass --ffmpeg <path> so videos merge with audio".to_string();
        emit(format!("WARNING: {w}"));
        warnings.push(w);
    }

    'embeds: for (i, e) in embeds.iter().enumerate() {
        if done >= cap {
            warnings.push(format!(
                "embed skipped (--max-videos {}): {} {}",
                cap, e.provider, e.id
            ));
            continue;
        }
        done += 1; // every attempt counts toward the cap, success or not
        let fname = format!("{:02}-{}-{}.mp4", i + 1, e.provider, e.id);
        let dest_dir = st.out.join("videos");
        tokio::fs::create_dir_all(&dest_dir).await?;
        let dest = dest_dir.join(&fname);

        let mut ok = false;
        let mut cancelled = false;
        let mut error = String::new();
        for _attempt in 0..2 {
            if stop.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let mut cmd = Command::new(&prog[0]);
            cmd.args(&prog[1..]);
            cmd.args([
                "--referer",
                &e.referer,
                "-f",
                "bv*[height<=1080]+ba",
                "--merge-output-format",
                "mp4",
                "--no-mtime",
                "--newline",
                "--retries",
                "3",
            ]);
            if let Some(ff) = &ffmpeg {
                cmd.args(["--ffmpeg-location", ff]);
            }
            cmd.args(["-o"]);
            cmd.arg(template_path(&dest));
            cmd.arg(&e.src);
            emit(format!("VIDEO {:02}/{} {} {}", i + 1, embeds.len(), e.provider, e.id));
            match tokio::task::block_in_place(|| run_ytdlp(&mut cmd, stop, &emit)) {
                Ok(Some((s, _))) if s.success() && dest.exists() => {
                    ok = true;
                    break;
                }
                Ok(Some((s, last))) if last.is_empty() => error = format!("yt-dlp: {s}"),
                Ok(Some((_, last))) => error = last,
                Ok(None) => {
                    cancelled = true;
                    break;
                }
                Err(err) => error = format!("failed to start yt-dlp: {err}"),
            }
        }

        if !ok {
            if !cancelled {
                warnings.push(format!("download failed: {} {} ({error})", e.provider, e.id));
            }
            // clean up partial and un-merged stream files left behind
            // ("<stem>.mp4.part", "<stem>.f137.mp4", ...)
            let prefix = format!("{:02}-{}-{}.", i + 1, e.provider, e.id);
            if let Ok(entries) = std::fs::read_dir(&dest_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with(&prefix) && name != fname {
                        std::fs::remove_file(entry.path()).ok();
                    }
                }
            }
            if cancelled {
                warnings.push(format!(
                    "video downloads cancelled ({saved} of {} done)",
                    embeds.len()
                ));
                break 'embeds;
            }
            continue;
        }
        saved += 1;

        // swap every occurrence of this embed on every page that has it
        let re = iframe_rewrite_regex(e.provider, &e.id);
        for occ in occurrences.iter().filter(|o| o.embed_index == i) {
            let page_path: PathBuf = st.out.join(&occ.page_file);
            if let (Ok(text), Some(re)) = (tokio::fs::read_to_string(&page_path).await, &re) {
                let rel = mapper::relative_link(&occ.page_file, &format!("videos/{fname}"));
                let tag = format!(
                    r#"<video controls preload="metadata" src="{rel}" style="width:100%;aspect-ratio:16/9;background:#000"></video>"#
                );
                let new_text = re.replace_all(&text, tag.as_str()).to_string();
                if new_text != text {
                    tokio::fs::write(&page_path, new_text).await?;
                }
            }
        }
    }
    Ok(warnings)
}

/// Dedicated downloader for a single video URL (YouTube, Vimeo, or any other
/// yt-dlp-supported site). Streams progress lines to `report`, honours `stop`,
/// and returns the path of the finished file.
pub fn download_direct(
    url: &str,
    out_dir: &Path,
    max_height: Option<u32>,
    audio_only: bool,
    ffmpeg_arg: Option<String>,
    report: &Option<std::sync::mpsc::Sender<Event>>,
    stop: &AtomicBool,
) -> Result<PathBuf> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        bail!("the link must start with http:// or https://");
    }

    let Some(prog) = find_ytdlp_sync() else {
        bail!("yt-dlp is not installed - run: pip install yt-dlp");
    };
    download_with(&prog, url, out_dir, max_height, audio_only, ffmpeg_arg, report, stop)
}


const PLAYLIST_REFUSED: &str =
    "this link is a playlist or channel, not a single video - open one video and paste its link";
/// `download_direct` with the yt-dlp command given by the caller.
#[allow(clippy::too_many_arguments)]
fn download_with(
    prog: &[String],
    url: &str,
    out_dir: &Path,
    max_height: Option<u32>,
    audio_only: bool,
    ffmpeg_arg: Option<String>,
    report: &Option<std::sync::mpsc::Sender<Event>>,
    stop: &AtomicBool,
) -> Result<PathBuf> {
    let emit = |line: String| {
        if let Some(tx) = report {
            let _ = tx.send(Event::Line(line));
        }
    };

    let ffmpeg = match ffmpeg_arg {
        Some(f) => Some(f),
        None => find_ffmpeg_sync(),
    };
    if audio_only && ffmpeg.is_none() {
        bail!("MP3 extraction needs ffmpeg - install it first (see HELP tab)");
    }
    if ffmpeg.is_none() {
        emit(
            "WARNING: ffmpeg not found - using the best pre-merged quality instead of 1080p".into(),
        );
    }

    std::fs::create_dir_all(out_dir)?;

    let fmt = match (audio_only, max_height, ffmpeg.as_ref()) {
        (true, _, _) => "bestaudio/best".to_string(),
        (false, Some(h), Some(_)) => format!("bv*[height<={h}]+ba/b[height<={h}]"),
        // without ffmpeg only pre-merged single-file formats are usable
        (false, Some(h), None) => format!("b[height<={h}]/b"),
        (false, None, Some(_)) => "bv*+ba/b".to_string(),
        (false, None, None) => "b/bv*+ba/b".to_string(),
    };

    // yt-dlp appends the final path (after merging / audio extraction) to this
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let path_file = std::env::temp_dir().join(format!(
        "offline-copy-path-{}-{}.txt",
        std::process::id(),
        RUN.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&path_file);

    // yt-dlp converts and then deletes any same-named file it finds, so MP3s
    // are made in a folder of their own and moved out when finished
    let work = if audio_only {
        let d = out_dir.join(format!(
            ".offline-copy-mp3-{}-{}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d)?;
        Some(WorkDir(d))
    } else {
        None
    };
    let dest_dir = work.as_ref().map_or(out_dir, |w| &w.0);

    let mut cmd = Command::new(&prog[0]);
    cmd.args(&prog[1..]);
    cmd.args([
        "--newline",
        "--no-playlist", // a video link that also names a playlist means the video
        "--playlist-items", // and a link to nothing but a playlist fetches nothing
        "0",
        "--no-mtime",
        "--retries",
        "5",
        "-f",
        &fmt,
        "-o",
    ]);
    cmd.arg(Path::new(&template_path(dest_dir)).join("%(title).100B.%(ext)s"));
    cmd.args(["--print-to-file", "after_move:filepath"]);
    cmd.arg(template_path(&path_file));
    if audio_only {
        cmd.args(["-x", "--audio-format", "mp3", "--audio-quality", "0"]);
    }
    if let Some(ff) = &ffmpeg {
        cmd.args(["--ffmpeg-location", ff]);
    }
    cmd.arg(url);

    emit(format!("downloading: {url}"));
    let started = std::time::SystemTime::now();
    let playlist = std::cell::Cell::new(false);
    let outcome = run_ytdlp(&mut cmd, stop, &|line: String| {
        if line.starts_with("[download] Downloading playlist:") {
            playlist.set(true);
        }
        emit(line);
    });
    let reported = std::fs::read_to_string(&path_file).ok().and_then(|t| {
        t.lines().rev().find(|l| !l.trim().is_empty()).map(|l| PathBuf::from(l.trim_end()))
    });
    let _ = std::fs::remove_file(&path_file);
    let (status, last_error) = match outcome {
        Ok(Some(done)) => done,
        // yt-dlp picks its .part file up again when the download is repeated;
        // an MP3's goes away with its work folder
        Ok(None) if work.is_none() && has_partial_since(out_dir, started) => {
            bail!("cancelled (partial file kept; download again to resume)")
        }
        Ok(None) => bail!("cancelled"),
        Err(e) => bail!("failed to start yt-dlp: {e}"),
    };
    if playlist.get() {
        bail!(PLAYLIST_REFUSED);
    }
    if !status.success() {
        if last_error.is_empty() {
            bail!("yt-dlp failed ({status})");
        }
        bail!("{last_error}");
    }
    let file = match reported.filter(|p| p.is_file()) {
        Some(p) => p,
        None => newest_file(dest_dir)?,
    };
    if work.is_none() {
        return Ok(file);
    }
    let target = free_name(out_dir, &file);
    std::fs::rename(&file, &target)?;
    Ok(target)
}

/// Removed with everything in it when the download ends, however it ends.
struct WorkDir(PathBuf);

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `file`'s name in `dir`, with " (2)", " (3)"... added if it is taken.
fn free_name(dir: &Path, file: &Path) -> PathBuf {
    let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().to_string();
    let (stem, ext) = (part(file.file_stem()), part(file.extension()));
    let mut target = dir.join(file.file_name().unwrap_or_default());
    let mut n = 2;
    while target.exists() {
        target = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    target
}

/// Is there a yt-dlp .part file in `dir` that was written to after `since`?
fn has_partial_since(dir: &Path, since: std::time::SystemTime) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| {
        entry.file_name().to_string_lossy().ends_with(".part")
            && std::fs::metadata(entry.path())
                .and_then(|m| m.modified())
                .is_ok_and(|t| t >= since)
    })
}

/// Fallback when yt-dlp reports no path.
fn newest_file(dir: &Path) -> Result<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir)?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            continue;
        }
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.ends_with(".part") || name.ends_with(".ytdl") || name.ends_with(".tmp") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if best.as_ref().map_or(true, |(t, _)| modified > *t) {
            best = Some((modified, p));
        }
    }
    match best {
        Some((_, p)) => Ok(p),
        None => bail!(
            "download finished but no file was found in {}",
            dir.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    fn fake_ytdlp() -> Vec<String> {
        // target/debug/deps/<test>.exe -> target/debug/examples/fake_ytdlp.exe
        let exe = std::env::current_exe().unwrap();
        let p = exe.parent().unwrap().parent().unwrap().join("examples").join("fake_ytdlp.exe");
        assert!(p.exists(), "{} missing - run plain `cargo test`", p.display());
        vec![p.to_string_lossy().to_string()]
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir()
            .join(format!("offline-copy-unit-{}-{n}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    struct Run {
        lines: mpsc::Receiver<Event>,
        result: mpsc::Receiver<Result<PathBuf>>,
        stop: Arc<AtomicBool>,
    }

    /// Start a download on its own thread so a hang fails the test instead of
    /// blocking it.
    fn start(mode: &str, dir: &Path) -> Run {
        start_as(mode, dir, false)
    }

    fn start_as(mode: &str, dir: &Path, audio: bool) -> Run {
        let (tx, lines) = mpsc::channel();
        let (rtx, result) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (url, dir, stop2) = (format!("https://fake/{mode}"), dir.to_path_buf(), stop.clone());
        std::thread::spawn(move || {
            let r = download_with(
                &fake_ytdlp(),
                &url,
                &dir,
                None,
                audio,
                Some("ffmpeg".into()),
                &Some(tx),
                &stop2,
            );
            let _ = rtx.send(r);
        });
        Run { lines, result, stop }
    }

    fn finish(run: &Run) -> Result<PathBuf> {
        run.result.recv_timeout(Duration::from_secs(20)).expect("download did not return")
    }

    fn log(run: &Run) -> Vec<String> {
        run.lines
            .try_iter()
            .filter_map(|e| match e {
                Event::Line(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    fn wait_for(p: &Path) {
        let t = Instant::now();
        while !p.exists() {
            assert!(t.elapsed() < Duration::from_secs(20), "{} never appeared", p.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn assert_no_heartbeat(file: &Path) {
        std::thread::sleep(Duration::from_millis(200));
        let a = std::fs::read_to_string(file).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let b = std::fs::read_to_string(file).unwrap();
        assert_eq!(a, b, "the downloader is still running");
    }

    #[test]
    fn progress_arrives_and_large_output_does_not_stall() {
        let dir = temp_dir("flood");
        let run = start("flood", &dir);
        assert_eq!(finish(&run).unwrap(), dir.join("clip.mp4"));
        let log = log(&run);
        let got: Vec<&str> =
            log.iter().filter(|l| l.contains("% of")).map(|l| l.as_str()).collect();
        let want: Vec<String> = ["10.0", "20.0", "30.0", "60.0", "100.0"]
            .iter()
            .map(|p| format!("[download]  {p}% of 1.00MiB"))
            .collect();
        assert_eq!(got, want);
        assert!(log.iter().any(|l| l == "WARNING: something minor"), "{log:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_stops_a_silent_download_and_its_children() {
        let dir = temp_dir("cancel");
        let beat = dir.join("heartbeat.txt");
        let run = start("hang", &dir);
        wait_for(&beat);
        let t = Instant::now();
        run.stop.store(true, Ordering::Relaxed);
        let e = finish(&run).unwrap_err();
        assert_eq!(e.to_string(), "cancelled");
        assert!(t.elapsed() < Duration::from_secs(3), "took {:?}", t.elapsed());
        assert_no_heartbeat(&beat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_mentions_the_partial_file_only_when_it_left_one() {
        let dir = temp_dir("cancel-partial");
        let old = dir.join("other.mp4.part"); // from some earlier download
        std::fs::write(&old, "x").unwrap();
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(hour_ago).unwrap();

        for (mode, want) in [
            ("hang", "cancelled"),
            ("hang-partial", "cancelled (partial file kept; download again to resume)"),
        ] {
            let _ = std::fs::remove_file(dir.join("heartbeat.txt"));
            let run = start(mode, &dir);
            wait_for(&dir.join("heartbeat.txt"));
            run.stop.store(true, Ordering::Relaxed);
            assert_eq!(finish(&run).unwrap_err().to_string(), want);
        }
        assert!(dir.join("clip.mp4.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_exit_reports_the_error_line() {
        let dir = temp_dir("fail");
        let e = finish(&start("fail", &dir)).unwrap_err();
        assert_eq!(e.to_string(), "ERROR: no such video");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_path_is_the_one_ytdlp_reports() {
        // a directory name with % must survive the output template
        let dir = temp_dir("skip 100%");
        std::fs::write(dir.join("clip.mp4"), "old download").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(dir.join("newer-unrelated.txt"), "x").unwrap();
        assert_eq!(finish(&start("skip", &dir)).unwrap(), dir.join("clip.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_video_url_inside_a_playlist_fetches_one_video() {
        let dir = temp_dir("args");
        let run = start("args", &dir);
        // no path reported: falls back to the newest file
        assert_eq!(finish(&run).unwrap(), dir.join("clip.mp4"));
        let log = log(&run);
        assert!(log.iter().any(|l| l.contains(" --no-playlist ")), "{log:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn mp3_extraction_leaves_existing_files_alone() {
        let dir = temp_dir("audio");
        std::fs::write(dir.join("clip.webm"), "my video").unwrap();
        std::fs::write(dir.join("clip.mp3"), "my old mp3").unwrap();
        assert_eq!(finish(&start_as("audio", &dir, true)).unwrap(), dir.join("clip (2).mp3"));
        assert_eq!(finish(&start_as("audio", &dir, true)).unwrap(), dir.join("clip (3).mp3"));
        // and nothing else is left behind
        assert_eq!(names(&dir), ["clip (2).mp3", "clip (3).mp3", "clip.mp3", "clip.webm"]);
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!(read("clip.webm"), "my video");
        assert_eq!(read("clip.mp3"), "my old mp3");
        assert_eq!(read("clip (2).mp3"), "new audio");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_or_cancelled_mp3_leaves_nothing_behind() {
        let dir = temp_dir("audio-fail");
        assert!(finish(&start_as("fail", &dir, true)).is_err());
        assert_eq!(names(&dir), Vec::<String>::new());

        let run = start_as("hang-partial", &dir, true);
        let t = Instant::now();
        while names(&dir).is_empty() {
            assert!(t.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        run.stop.store(true, Ordering::Relaxed);
        assert_eq!(finish(&run).unwrap_err().to_string(), "cancelled");
        assert_eq!(names(&dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_playlist_link_is_refused_without_downloading() {
        for audio in [false, true] {
            let dir = temp_dir("playlist");
            std::fs::write(dir.join("other.mp4"), "x").unwrap();
            let e = finish(&start_as("playlist", &dir, audio)).unwrap_err();
            assert_eq!(e.to_string(), PLAYLIST_REFUSED);
            assert_eq!(names(&dir), ["other.mp4"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn state_with_embeds(out: &Path, ids: &[&str]) -> State {
        let mut st = crate::crawler::new_state(out.to_path_buf());
        let html: String = ids
            .iter()
            .map(|id| format!(r#"<iframe src="https://www.youtube.com/embed/{id}"></iframe>"#))
            .collect();
        std::fs::write(out.join("index.html"), html).unwrap();
        st.pages.push(crate::crawler::PageRec {
            file: "index.html".into(),
            final_url: "http://site.test/".into(),
            base_tag: None,
            is_css: false,
        });
        st
    }

    #[test]
    fn abort_stops_embed_downloads_and_their_children() {
        let dir = temp_dir("embed-abort");
        let beat = dir.join("videos").join("heartbeat.txt");
        let st = state_with_embeds(&dir, &["hang-0001", "hang-0002"]);
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, (tx, rx)) = (stop.clone(), mpsc::channel());
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let r = rt.block_on(process(
                &st,
                Some(fake_ytdlp()),
                None,
                Some("ffmpeg".into()),
                &None,
                Some(&stop2),
            ));
            let _ = tx.send(r);
        });
        wait_for(&beat);
        stop.store(true, Ordering::Relaxed);
        let warnings = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("abort was ignored while a video was downloading")
            .unwrap();
        assert_eq!(warnings, ["video downloads cancelled (0 of 2 done)"]);
        assert_no_heartbeat(&beat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_embed_reports_why_and_leaves_no_fragments() {
        let dir = temp_dir("embed-fail");
        let st = state_with_embeds(&dir, &["fail-0001"]);
        let w = process(&st, Some(fake_ytdlp()), None, Some("ffmpeg".into()), &None, None)
            .await
            .unwrap();
        assert_eq!(w, ["download failed: youtube fail-0001 (ERROR: no such video)"]);
        assert_eq!(std::fs::read_dir(dir.join("videos")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real downloads of a Creative Commons clip (Big Buck Bunny, 144p); needs
    /// network plus yt-dlp and ffmpeg on PATH.
    #[test]
    #[ignore = "run manually: cargo test -- --ignored --nocapture"]
    fn direct_download_youtube() {
        let dir = temp_dir("real 100%");
        let get = |audio: bool| {
            let (tx, rx) = mpsc::channel();
            let printer = std::thread::spawn(move || {
                let t = Instant::now();
                let mut progress: Vec<Duration> = Vec::new();
                for e in rx {
                    if let Event::Line(l) = e {
                        println!("{:7.2}s {l}", t.elapsed().as_secs_f32());
                        if l.contains("% of") {
                            progress.push(t.elapsed());
                        }
                    }
                }
                progress
            });
            let path = download_direct(
                "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
                &dir,
                Some(144),
                audio,
                None,
                &Some(tx),
                &AtomicBool::new(false),
            )
            .expect("download failed");
            println!("         => {}", path.display());
            assert!(std::fs::metadata(&path).unwrap().len() > 10_000);
            (path, printer.join().unwrap())
        };
        let (video, progress) = get(false);
        assert!(progress.len() > 5, "only {} progress lines", progress.len());
        assert!(progress.last() > progress.first(), "progress arrived all at once");

        // already there: the existing file is named, not the newest one
        std::fs::write(dir.join("newer.txt"), "x").unwrap();
        assert_eq!(get(false).0, video);
        // the path after extraction, not the intermediate audio file
        let mp3 = get(true).0;
        assert_eq!(mp3, video.with_extension("mp3"));
        assert!(video.exists(), "making the MP3 removed the saved video");
        let _ = std::fs::remove_dir_all(&dir);
    }
}