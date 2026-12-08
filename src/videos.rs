use anyhow::Result;
use regex::Regex;
use std::path::PathBuf;

use crate::crawler::{Event, State};
use crate::mapper;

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

async fn find_ytdlp() -> Option<Vec<String>> {
    let candidates: Vec<Vec<&str>> = vec![
        vec!["yt-dlp"],
        vec!["python", "-m", "yt_dlp"],
        vec!["py", "-m", "yt_dlp"],
    ];
    for cand in candidates {
        let mut cmd = tokio::process::Command::new(cand[0]);
        cmd.args(&cand[1..]);
        cmd.arg("--version");
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        if let Ok(status) = cmd.status().await {
            if status.success() {
                return Some(cand.iter().map(|s| s.to_string()).collect());
            }
        }
    }
    None
}

/// yt-dlp needs ffmpeg to merge best-video + best-audio. Probe PATH; when
/// absent, the caller is warned and downloads may come out un-merged.
async fn find_ffmpeg() -> Option<String> {
    if let Ok(out) = tokio::process::Command::new("where")
        .arg("ffmpeg")
        .output()
        .await
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = s.lines().next() {
                if !first.trim().is_empty() {
                    return Some(first.trim().to_string());
                }
            }
        }
    }
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.arg("-version");
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    if let Ok(status) = cmd.status().await {
        if status.success() {
            return Some("ffmpeg".to_string());
        }
    }
    None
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
    max_videos: Option<usize>,
    ffmpeg_arg: Option<String>,
    report: &Option<std::sync::mpsc::Sender<Event>>,
    quiet: bool,
    stop_flag: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<String>> {
    let emit = |line: String| {
        if !quiet {
            println!("{line}");
        }
        if let Some(tx) = report {
            let _ = tx.send(Event::Line(line));
        }
    };
    let (embeds, occurrences) = scan(st);
    if embeds.is_empty() {
        return Ok(vec![]);
    }
    emit(format!("found {} video embed(s)", embeds.len()));

    let Some(prog) = find_ytdlp().await else {
        let mut warnings = vec![];
        for e in &embeds {
            warnings.push(format!("embed left as-is (yt-dlp not found): {} {}", e.provider, e.id));
        }
        return Ok(warnings);
    };

    let cap = max_videos.unwrap_or(usize::MAX);
    let mut warnings = Vec::new();
    let mut done = 0usize;

    let ffmpeg = match ffmpeg_arg {
        Some(f) => Some(f),
        None => find_ffmpeg().await,
    };
    if ffmpeg.is_none() {
        let w = "ffmpeg not found - pass --ffmpeg <path> so videos merge with audio".to_string();
        emit(format!("WARNING: {w}"));
        warnings.push(w);
    }

    for (i, e) in embeds.iter().enumerate() {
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
        for _attempt in 0..2 {
            if let Some(stop) = &stop_flag {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    warnings.push(format!("cancelled before: {} {}", e.provider, e.id));
                    break;
                }
            }
            let mut cmd = tokio::process::Command::new(&prog[0]);
            cmd.args(&prog[1..]);
            cmd.args([
                "--referer",
                &e.referer,
                "-f",
                "bv*[height<=1080]+ba",
                "--merge-output-format",
                "mp4",
                "--no-mtime",
                "--no-progress",
                "--retries",
                "3",
            ]);
            if let Some(ff) = &ffmpeg {
                cmd.args(["--ffmpeg-location", ff]);
            }
            cmd.args(["-o"]);
            cmd.arg(&dest);
            cmd.arg(&e.src);
            emit(format!("VIDEO {:02}/{} {} {}", i + 1, embeds.len(), e.provider, e.id));
            match cmd.status().await {
                Ok(s) if s.success() && dest.exists() => {
                    ok = true;
                    break;
                }
                _ => continue,
            }
        }

        if !ok {
            warnings.push(format!("download failed: {} {}", e.provider, e.id));
            // clean up un-merged stream files left behind (e.g. missing ffmpeg)
            let prefix = dest
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Ok(entries) = std::fs::read_dir(&dest_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with(&prefix) && name != prefix {
                        std::fs::remove_file(entry.path()).ok();
                    }
                }
            }
            continue;
        }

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
