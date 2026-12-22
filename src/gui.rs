use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui;
use egui::{Align, Color32, Grid, Layout, RichText, ScrollArea, Sense, Vec2};

use crate::crawler::Event;
use crate::pipeline::{self, Params};
use crate::theme;

const MAX_LOG_LINES: usize = 4000;
/// Room for "PAGES 0000  ASSETS 0000  00000.0 MB" next to the action buttons.
const STATS_WIDTH: f32 = 260.0;
/// Rows ending in a button: tall enough to keep label, field and button centred.
const BUTTON_ROW_HEIGHT: f32 = 35.0;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Mirror,
    Download,
    Help,
}

pub struct App {
    // mirror form
    url: String,
    output: String,
    cookie: String,
    headers: String,
    include_hosts: String,
    include_paths: String,
    exclude_paths: String,
    max_depth: u32,
    max_pages: usize,
    concurrency: usize,
    delay: u64,
    ignore_robots: bool,
    with_videos: bool,
    limit_videos: bool,
    max_videos: String,
    ffmpeg: String,

    // downloader form
    dl_url: String,
    dl_dir: String,
    dl_quality: usize, // 0 = best, 1 = 1080p, 2 = mp3
    dl_running: bool,
    dl_stop: Arc<AtomicBool>,
    dl_percent: Option<f32>,
    dl_result: Option<(String, Color32)>,

    // shared
    tab: Tab,
    detection: Option<(bool, bool)>, // (yt-dlp, ffmpeg)

    // run state
    running: bool,
    stop: Arc<AtomicBool>,
    capturing: bool,
    capture_stop: Arc<AtomicBool>,
    rx: Option<std::sync::mpsc::Receiver<Event>>,
    log: Vec<String>,
    pages: usize,
    assets: usize,
    bytes: u64,
    phase: String,
    summary: Option<String>,
    error: Option<String>,
}

impl Default for App {
    fn default() -> Self {
        let detection = Some((
            crate::videos::find_ytdlp_sync().is_some(),
            crate::videos::find_ffmpeg_sync().is_some(),
        ));
        Self {
            url: String::new(),
            output: String::new(),
            cookie: String::new(),
            headers: String::new(),
            include_hosts: String::new(),
            include_paths: String::new(),
            exclude_paths: String::new(),
            max_depth: 4,
            max_pages: 500,
            concurrency: 4,
            delay: 0,
            ignore_robots: false,
            with_videos: false,
            limit_videos: false,
            max_videos: String::new(),
            ffmpeg: String::new(),

            dl_url: String::new(),
            dl_dir: String::new(),
            dl_quality: 1,
            dl_running: false,
            dl_stop: Arc::new(AtomicBool::new(false)),
            dl_percent: None,
            dl_result: None,

            tab: Tab::Mirror,
            detection,

            running: false,
            stop: Arc::new(AtomicBool::new(false)),
            capturing: false,
            capture_stop: Arc::new(AtomicBool::new(false)),
            rx: None,
            log: Vec::new(),
            pages: 0,
            assets: 0,
            bytes: 0,
            phase: String::new(),
            summary: None,
            error: None,
        }
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';', '\n'])
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// "[download]  45.2% of ..." -> 45.2
fn parse_download_percent(line: &str) -> Option<f32> {
    let rest = line.strip_prefix("[download]")?;
    for tok in rest.split_whitespace() {
        if let Some(pct) = tok.strip_suffix('%') {
            return pct.parse::<f32>().ok();
        }
    }
    None
}

/// Status text and colour for a run that ended with error `e`. The workers'
/// "cancelled ..." errors mean the user stopped it, which is not a failure.
fn error_status(e: &str) -> (String, Color32) {
    match e.strip_prefix("cancelled") {
        Some(rest) => (format!("CANCELLED{rest}"), theme::AMBER),
        None => (format!("FAILED: {e}"), theme::RED),
    }
}

impl App {
    /// Log how a run that ended with error `e` ended and return its status.
    fn log_error(&mut self, e: &str) -> (String, Color32) {
        let status = error_status(e);
        self.push_log(if e.starts_with("cancelled") {
            status.0.clone()
        } else {
            format!("ERROR {e}")
        });
        status
    }

    fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > MAX_LOG_LINES {
            let drop = self.log.len() - MAX_LOG_LINES;
            self.log.drain(0..drop);
        }
    }

    fn busy(&self) -> bool {
        self.running || self.capturing || self.dl_running
    }

    fn build_params(&self) -> Result<Params, String> {
        if self.url.trim().is_empty() {
            return Err("Enter an entry URL first.".into());
        }
        if self.busy() {
            return Err("Another operation is still running.".into());
        }
        Ok(Params {
            url: self.url.trim().to_string(),
            out: if self.output.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(self.output.trim()))
            },
            cookie: if self.cookie.trim().is_empty() {
                None
            } else {
                Some(self.cookie.trim().to_string())
            },
            headers: split_list(&self.headers),
            include_hosts: split_list(&self.include_hosts),
            include_paths: split_list(&self.include_paths),
            exclude_paths: split_list(&self.exclude_paths),
            max_depth: self.max_depth,
            max_pages: self.max_pages,
            concurrency: self.concurrency,
            delay: self.delay,
            ignore_robots: self.ignore_robots,
            user_agent: "Mozilla/5.0 (compatible; offline-copy/0.1)".to_string(),
            with_videos: self.with_videos,
            max_videos: if self.limit_videos {
                Some(self.max_videos.trim().parse().unwrap_or(1))
            } else {
                None
            },
            ffmpeg: if self.ffmpeg.trim().is_empty() {
                None
            } else {
                Some(self.ffmpeg.trim().to_string())
            },
        })
    }

    /// Spawn the browser-based login/cookie-capture flow.
    fn start_capture(&mut self) {
        if self.capturing || self.busy() {
            return;
        }
        if self.url.trim().is_empty() {
            self.error = Some("Enter the site URL first, then capture cookies.".into());
            return;
        }
        self.capturing = true;
        self.capture_stop = Arc::new(AtomicBool::new(false));
        let stop = self.capture_stop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Event>();
        self.rx = Some(rx);
        let url = self.url.trim().to_string();

        std::thread::spawn(move || {
            let tx_b = tx.clone();
            let inner = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                crate::capture::capture(url, &tx_b, stop)
            }));
            let result = match inner {
                Ok(r) => r,
                Err(p) => Err(anyhow::anyhow!("capture worker panicked: {p:?}")),
            };
            match result {
                Ok(header) => {
                    let _ = tx.send(Event::CaptureDone(Ok(header)));
                }
                Err(e) => {
                    let _ = tx.send(Event::CaptureDone(Err(format!("{e:#}"))));
                }
            }
        });
    }

    fn start(&mut self) {
        let params = match self.build_params() {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        self.summary = None;
        self.log.clear();
        self.pages = 0;
        self.assets = 0;
        self.bytes = 0;
        self.phase = "starting".to_string();
        self.running = true;
        self.stop = Arc::new(AtomicBool::new(false));

        let (tx, rx) = std::sync::mpsc::channel::<Event>();
        self.rx = Some(rx);
        let stop = self.stop.clone();

        std::thread::spawn(move || {
            let tx2 = tx.clone();
            let inner = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build();
                match rt {
                    Ok(rt) => rt.block_on(pipeline::run(params, Some(tx2), stop)),
                    Err(e) => Err(anyhow::anyhow!("failed to start async runtime: {e}")),
                }
            }));
            let result = match inner {
                Ok(r) => r,
                Err(p) => Err(anyhow::anyhow!("worker panicked: {p:?}")),
            };
            match result {
                // a successful run already sent its own Finished event
                Ok(_) => {}
                Err(e) => {
                    let _ = tx.send(Event::Finished(Err(format!("{e:#}"))));
                }
            }
        });
    }

    fn abort(&mut self) {
        if self.running {
            self.stop.store(true, Ordering::Relaxed);
            self.push_log("CANCELLED - stop requested...".into());
        }
    }

    fn cancel_download(&mut self) {
        if self.dl_running {
            self.dl_stop.store(true, Ordering::Relaxed);
            self.push_log("CANCELLED - download stop requested...".into());
        }
    }

    /// Dedicated single-video download (YouTube/Vimeo/any yt-dlp site).
    fn start_download(&mut self) {
        if self.busy() {
            return;
        }
        let url = self.dl_url.trim().to_string();
        if url.is_empty() {
            self.error = Some("Paste a video link first.".into());
            return;
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            self.error = Some("The link must start with http:// or https://".into());
            return;
        }
        let out_dir = if self.dl_dir.trim().is_empty() {
            PathBuf::from("downloads")
        } else {
            PathBuf::from(self.dl_dir.trim())
        };
        let max_height = match self.dl_quality {
            0 => None,
            2 => None,
            _ => Some(1080),
        };
        let audio_only = self.dl_quality == 2;
        let ffmpeg = if self.ffmpeg.trim().is_empty() {
            None
        } else {
            Some(self.ffmpeg.trim().to_string())
        };

        self.error = None;
        self.dl_result = None;
        self.dl_percent = None;
        self.dl_running = true;
        self.dl_stop = Arc::new(AtomicBool::new(false));
        let stop = self.dl_stop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Event>();
        self.rx = Some(rx);

        std::thread::spawn(move || {
            let inner = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::videos::download_direct(
                    &url,
                    &out_dir,
                    max_height,
                    audio_only,
                    ffmpeg,
                    &Some(tx.clone()),
                    &stop,
                )
            }));
            let result = match inner {
                Ok(r) => r,
                Err(p) => Err(anyhow::anyhow!("download worker panicked: {p:?}")),
            };
            match result {
                Ok(path) => {
                    let _ = tx.send(Event::DownloadDone(Ok(path.to_string_lossy().to_string())));
                }
                Err(e) => {
                    let _ = tx.send(Event::DownloadDone(Err(format!("{e:#}"))));
                }
            }
        });
    }
}

// ---------------------------------------------------------------- view

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.show(ctx);
    }
}

impl App {
    fn show(&mut self, ctx: &egui::Context) {
        // drain progress events (collect first to avoid borrow conflicts)
        let mut events: Vec<Event> = Vec::new();
        if let Some(rx) = &self.rx {
            let mut budget = 200;
            while budget > 0 {
                budget -= 1;
                match rx.try_recv() {
                    Ok(ev) => events.push(ev),
                    Err(_) => break,
                }
            }
        }
        let mut mirror_done = false;
        let mut capture_done = false;
        let mut dl_done = false;
        for ev in events {
            match ev {
                Event::Line(line) => {
                    if line.starts_with("[download]") {
                        self.dl_percent = parse_download_percent(&line);
                    }
                    self.push_log(line);
                }
                Event::Phase(p) => {
                    self.phase = p.to_string();
                    self.push_log(format!("--- {p} ---"));
                }
                Event::Progress { pages, assets, bytes } => {
                    self.pages = pages;
                    self.assets = assets;
                    self.bytes = bytes;
                }
                Event::Cookies { header, names } => {
                    self.cookie = header;
                    self.push_log(format!("captured {names} cookie(s) -> COOKIES field updated"));
                }
                Event::CaptureDone(result) => {
                    capture_done = true;
                    if let Err(e) = result {
                        self.push_log(format!("ERROR {e}"));
                        self.error = Some(e);
                    }
                }
                Event::DownloadDone(result) => {
                    dl_done = true;
                    self.dl_percent = None;
                    match result {
                        Ok(p) => {
                            self.dl_result = Some((format!("saved to: {p}"), theme::LIME));
                            self.push_log(format!("saved: {p}"));
                        }
                        Err(e) => {
                            self.dl_result = Some(self.log_error(&e));
                        }
                    }
                }
                Event::Finished(text) => {
                    mirror_done = true;
                    match text {
                        Ok(t) => {
                            self.push_log("==== done ====".into());
                            self.summary = Some(t);
                        }
                        Err(e) => {
                            self.summary = Some(self.log_error(&e).0);
                        }
                    }
                }
            }
        }
        if mirror_done {
            self.running = false;
            self.rx = None;
        }
        if capture_done {
            self.capturing = false;
            self.rx = None;
        }
        if dl_done {
            self.dl_running = false;
            self.dl_percent = None;
            self.rx = None;
        }
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        // top banner
        egui::TopBottomPanel::top("banner")
            .frame(egui::Frame::none().fill(theme::PANEL))
            .show(ctx, |ui| {
                paint_banner(ui);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG).inner_margin(12.0))
            .show(ctx, |ui| {
                theme::paint_backdrop(ui);

                // ---- tab bar ----
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    if theme::neon_tab(ui, "MIRROR", self.tab == Tab::Mirror).clicked() {
                        self.tab = Tab::Mirror;
                    }
                    if theme::neon_tab(ui, "DOWNLOAD", self.tab == Tab::Download).clicked() {
                        self.tab = Tab::Download;
                    }
                    if theme::neon_tab(ui, "HELP", self.tab == Tab::Help).clicked() {
                        self.tab = Tab::Help;
                    }
                });
                ui.add_space(6.0);

                let tab = self.tab;
                match tab {
                    Tab::Mirror => self.mirror_view(ui),
                    Tab::Download => self.download_view(ui),
                    Tab::Help => self.help_view(ui),
                }

                if tab != Tab::Help {
                    ui.add_space(4.0);
                    self.shared_log(ui);

                    // slow scanline sweep while any operation is active
                    if self.busy() {
                        let rect = ui.max_rect();
                        let t = ((ui.input(|i| i.time) % 7.0) / 7.0) as f32;
                        let y = rect.top() + t * rect.height();
                        ui.painter().line_segment(
                            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                            egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(0, 229, 255, 26)),
                        );
                    }
                }
            });
    }
}

// ---------------------------------------------------------------- mirror tab

impl App {
    fn mirror_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("TARGET URL").color(theme::CYAN_DIM)),
            );
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.url)
                    .hint_text("https://example.com/api/vault/enter?t=...")
                    .desired_width(ui.available_width() - 8.0)
                    .font(egui::TextStyle::Monospace),
            );
            if !self.busy() && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.start();
            }
        });
        ui.horizontal(|ui| {
            ui.set_min_height(BUTTON_ROW_HEIGHT);
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("OUTPUT DIR").color(theme::CYAN_DIM)),
            );
            // button first, from the right; the field takes whatever is left
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!self.busy(), egui::Button::new("Browse...")).clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.output = dir.to_string_lossy().to_string();
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.output)
                        .hint_text("default: ./offline-<host>")
                        .desired_width(ui.available_width() - 8.0)
                        .font(egui::TextStyle::Monospace),
                );
            });
        });
        ui.horizontal(|ui| {
            ui.set_min_height(BUTTON_ROW_HEIGHT);
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("COOKIES").color(theme::CYAN_DIM)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::neon_button(ui, "LOGIN+CAPTURE", theme::VIOLET, !self.busy()).clicked() {
                    self.start_capture();
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.cookie)
                        .hint_text("name=value; ...  or use LOGIN+CAPTURE")
                        .desired_width(ui.available_width() - 8.0)
                        .font(egui::TextStyle::Monospace),
                );
            });
        });
        if self.capturing {
            ui.label(
                RichText::new(
                    ">> log in inside the opened browser window, then press DONE to capture the cookies",
                )
                .color(theme::VIOLET)
                .text_style(egui::TextStyle::Monospace),
            );
        }

        ui.add_space(2.0);
        ui.checkbox(
            &mut self.with_videos,
            RichText::new("grab Vimeo/YouTube embeds as local MP4s").color(theme::TEXT),
        );
        if self.with_videos {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.checkbox(
                    &mut self.limit_videos,
                    RichText::new("limit count to").color(theme::TEXT_WEAK),
                );
                ui.add_enabled(
                    self.limit_videos,
                    egui::TextEdit::singleline(&mut self.max_videos)
                        .desired_width(42.0)
                        .font(egui::TextStyle::Monospace),
                );
                ui.label(RichText::new("ffmpeg").color(theme::CYAN_DIM));
                ui.add(
                    egui::TextEdit::singleline(&mut self.ffmpeg)
                        .hint_text("auto-detect")
                        .desired_width((ui.available_width() - 8.0).min(240.0))
                        .font(egui::TextStyle::Monospace),
                );
            });
        }
        ui.checkbox(
            &mut self.ignore_robots,
            RichText::new("ignore robots.txt (only for content you have legitimate access to)")
                .color(theme::TEXT),
        );

        ui.collapsing(
            RichText::new("ADVANCED").color(theme::VIOLET),
            |ui| {
                Grid::new("adv").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new("max page depth").color(theme::CYAN_DIM));
                    ui.add(egui::DragValue::new(&mut self.max_depth).clamp_range(1..=30));
                    ui.end_row();
                    ui.label(RichText::new("max pages").color(theme::CYAN_DIM));
                    ui.add(egui::DragValue::new(&mut self.max_pages).clamp_range(1..=100000));
                    ui.end_row();
                    ui.label(RichText::new("parallel requests").color(theme::CYAN_DIM));
                    ui.add(egui::DragValue::new(&mut self.concurrency).clamp_range(1..=16));
                    ui.end_row();
                    ui.label(RichText::new("delay per request (ms)").color(theme::CYAN_DIM));
                    ui.add(egui::DragValue::new(&mut self.delay).clamp_range(0..=10000));
                    ui.end_row();
                    ui.label(RichText::new("extra headers").color(theme::CYAN_DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.headers)
                            .hint_text("Name: value (comma separated)")
                            .desired_width(320.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                    ui.label(RichText::new("include hosts").color(theme::CYAN_DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.include_hosts)
                            .hint_text("cdn.example.com, img.example.com")
                            .desired_width(320.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                    ui.label(RichText::new("include paths").color(theme::CYAN_DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.include_paths)
                            .hint_text("substring filters, comma separated")
                            .desired_width(320.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                    ui.label(RichText::new("exclude paths").color(theme::CYAN_DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.exclude_paths)
                            .hint_text("substring filters, comma separated")
                            .desired_width(320.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.end_row();
                });
            },
        );

        ui.add_space(4.0);

        let stats = RichText::new(format!(
            "PAGES {:04}  ASSETS {:04}  {:7.1} MB",
            self.pages,
            self.assets,
            self.bytes as f64 / 1024.0 / 1024.0
        ))
        .color(theme::CYAN)
        .text_style(egui::TextStyle::Monospace);
        let mut stats = Some(stats);

        // ---- action row ----
        ui.horizontal(|ui| {
            if theme::neon_button(ui, "INITIATE", theme::CYAN, !self.busy()).clicked() {
                self.start();
            }
            if theme::neon_button(ui, "ABORT", theme::MAGENTA, self.running).clicked() {
                self.abort();
            }
            if self.capturing {
                if theme::neon_button(ui, "DONE", theme::LIME, true).clicked() {
                    self.capture_stop.store(true, Ordering::Relaxed);
                    self.push_log("DONE pressed - capturing cookies...".into());
                }
            }
            if ui.available_width() >= STATS_WIDTH {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(stats.take().unwrap_or_default());
                });
            }
        });
        // narrow window: the counters get their own line
        if let Some(stats) = stats {
            ui.label(stats);
        }

        if self.running {
            theme::neon_progress(ui, theme::CYAN, None);
            ui.label(
                RichText::new(format!(">> {} ...", self.phase))
                    .color(theme::CYAN)
                    .text_style(egui::TextStyle::Monospace),
            );
        }

        if let Some(err) = &self.error {
            ui.label(RichText::new(format!("! {err}")).color(theme::RED));
        }
        if let Some(s) = &self.summary {
            ui.collapsing(RichText::new("RUN REPORT").color(theme::LIME), |ui| {
                ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                    for l in s.lines() {
                        ui.monospace(RichText::new(l).color(theme::log_color(l)));
                    }
                });
            });
        }
    }
}

// ---------------------------------------------------------------- download tab

impl App {
    fn download_view(&mut self, ui: &mut egui::Ui) {
        let (ytdlp_ok, ffmpeg_ok) = self.detection.unwrap_or((false, false));

        ui.horizontal(|ui| {
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("VIDEO URL").color(theme::CYAN_DIM)),
            );
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.dl_url)
                    .hint_text("https://www.youtube.com/watch?v=...  Vimeo, TikTok, X, ...")
                    .desired_width(ui.available_width() - 8.0)
                    .font(egui::TextStyle::Monospace),
            );
            if !self.busy() && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.start_download();
            }
        });
        ui.horizontal(|ui| {
            ui.set_min_height(BUTTON_ROW_HEIGHT);
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("SAVE TO").color(theme::CYAN_DIM)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!self.dl_running, egui::Button::new("Browse...")).clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.dl_dir = dir.to_string_lossy().to_string();
                    }
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.dl_dir)
                        .hint_text("default: .\\downloads")
                        .desired_width(ui.available_width() - 8.0)
                        .font(egui::TextStyle::Monospace),
                );
            });
        });

        ui.horizontal(|ui| {
            ui.add_sized(
                [92.0, 18.0],
                egui::Label::new(RichText::new("QUALITY").color(theme::CYAN_DIM)),
            );
            ui.radio_value(
                &mut self.dl_quality,
                1,
                RichText::new("best 1080p").color(theme::TEXT),
            );
            ui.radio_value(
                &mut self.dl_quality,
                0,
                RichText::new("best available").color(theme::TEXT),
            );
            ui.radio_value(
                &mut self.dl_quality,
                2,
                RichText::new("MP3 (audio only)").color(theme::TEXT),
            );
        });

        ui.horizontal(|ui| {
            let (c1, c2) = if ytdlp_ok {
                (theme::LIME, "READY")
            } else {
                (theme::RED, "MISSING")
            };
            ui.label(
                RichText::new(format!("yt-dlp [{c2}]"))
                    .color(c1)
                    .text_style(egui::TextStyle::Monospace),
            );
            let (c3, c4) = if ffmpeg_ok {
                (theme::LIME, "READY")
            } else {
                (theme::RED, "MISSING")
            };
            ui.label(
                RichText::new(format!("ffmpeg [{c4}]"))
                    .color(c3)
                    .text_style(egui::TextStyle::Monospace),
            );
            ui.label(
                RichText::new("see HELP for install steps")
                    .text_style(egui::TextStyle::Small)
                    .color(theme::TEXT_WEAK),
            );
        });
        if !ffmpeg_ok && self.dl_quality != 2 {
            ui.label(
                RichText::new(
                    "! ffmpeg missing - the best PRE-MERGED quality will be used instead of 1080p",
                )
                .color(theme::AMBER)
                .text_style(egui::TextStyle::Small),
            );
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::neon_button(ui, "DOWNLOAD", theme::CYAN, !self.busy() && !self.dl_url.trim().is_empty())
                .clicked()
            {
                self.start_download();
            }
            if theme::neon_button(ui, "CANCEL", theme::MAGENTA, self.dl_running).clicked() {
                self.cancel_download();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let status = if self.dl_running {
                    format!(
                        "downloading {}",
                        self.dl_percent.map_or(String::new(), |p| format!("{p:5.1}%"))
                    )
                } else {
                    String::new()
                };
                ui.label(
                    RichText::new(status)
                        .color(theme::CYAN)
                        .text_style(egui::TextStyle::Monospace),
                );
            });
        });

        if self.dl_running {
            theme::neon_progress(ui, theme::CYAN, self.dl_percent);
        }

        if let Some((text, color)) = &self.dl_result {
            ui.label(
                RichText::new(text).color(*color).text_style(egui::TextStyle::Monospace),
            );
        }
    }
}

// ---------------------------------------------------------------- help tab

impl App {
    fn help_view(&self, ui: &mut egui::Ui) {
        let (ytdlp_ok, ffmpeg_ok) = self.detection.unwrap_or((false, false));

        ScrollArea::vertical().show(ui, |ui| {
            ui.label(RichText::new("SYSTEM STATUS").color(theme::CYAN));
            Grid::new("status").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("yt-dlp (the download engine)").color(theme::TEXT));
                let (c, t) = if ytdlp_ok {
                    (theme::LIME, "READY")
                } else {
                    (theme::RED, "MISSING - install with: pip install yt-dlp")
                };
                ui.label(RichText::new(t).color(c).text_style(egui::TextStyle::Monospace));
                ui.end_row();
                ui.label(RichText::new("ffmpeg (merges video + audio)").color(theme::TEXT));
                let (c, t) = if ffmpeg_ok {
                    (theme::LIME, "READY")
                } else {
                    (
                        theme::RED,
                        "MISSING - install with: winget install Gyan.FFmpeg",
                    )
                };
                ui.label(RichText::new(t).color(c).text_style(egui::TextStyle::Monospace));
                ui.end_row();
            });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);
            ui.label(RichText::new("SUPPORTED PLATFORMS (DOWNLOAD tab)").color(theme::CYAN));
            ui.label(
                RichText::new(
                    "YouTube, YouTube Music, Vimeo, Twitter / X, Instagram, Facebook, TikTok, \
                     Twitch, Dailymotion, Reddit, SoundCloud, Bilibili, Rumble, VK, \
                     Odnoklassniki, Pinterest, Steam, Tumblr, Arte, Internet Archive, \
                     Bandcamp, Naver TV - and 1000+ more.",
                )
                .color(theme::TEXT),
            );
            ui.label(
                RichText::new("full supported-sites list: https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md")
                    .color(theme::CYAN_DIM)
                    .text_style(egui::TextStyle::Monospace),
            );
            ui.label(
                RichText::new(
                    "DRM-protected streams (Netflix, Disney+, most paid streaming) can NOT be downloaded.",
                )
                .color(theme::AMBER)
                .text_style(egui::TextStyle::Small),
            );

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);
            ui.label(RichText::new("HOW TO: DOWNLOAD A VIDEO").color(theme::CYAN));
            for step in [
                "1. DOWNLOAD tab - paste any supported link",
                "2. pick a quality (1080p / best / MP3 audio) and a folder",
                "3. press DOWNLOAD - progress and the saved file appear below",
            ] {
                ui.label(
                    RichText::new(step)
                        .color(theme::TEXT)
                        .text_style(egui::TextStyle::Monospace),
                );
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);
            ui.label(RichText::new("HOW TO: MIRROR A MEMBER SITE").color(theme::CYAN));
            for step in [
                "1. MIRROR tab - paste the entry or token link exactly as you got it",
                "2. optional: LOGIN+CAPTURE opens an isolated browser - log in, press DONE",
                "3. INITIATE mirrors every page, image, PDF and (optionally) embedded video",
                "4. open the output folder's index.html - everything works offline",
            ] {
                ui.label(
                    RichText::new(step)
                        .color(theme::TEXT)
                        .text_style(egui::TextStyle::Monospace),
                );
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(4.0);
            ui.label(RichText::new("NOTES").color(theme::CYAN));
            for note in [
                "- only same-host pages are followed (use include hosts for CDNs)",
                "- off-site links stay clickable but need internet",
                "- robots.txt is respected unless you tick ignore",
                "- mirror only content you have legitimate access to; personal use",
            ] {
                ui.label(
                    RichText::new(note)
                        .color(theme::TEXT_WEAK)
                        .text_style(egui::TextStyle::Monospace),
                );
            }
        });
    }
}

// ---------------------------------------------------------------- shared log

impl App {
    fn shared_log(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
            if self.log.is_empty() {
                let hint = match self.tab {
                    Tab::Mirror => ">> standby - paste an entry URL and press INITIATE",
                    Tab::Download => ">> standby - paste a video link and press DOWNLOAD",
                    Tab::Help => "",
                };
                if !hint.is_empty() {
                    ui.label(RichText::new(hint).color(theme::TEXT_WEAK));
                }
            }
            for line in &self.log {
                ui.monospace(RichText::new(line).color(theme::log_color(line)));
            }
        });
    }
}

fn paint_banner(ui: &mut egui::Ui) {
    theme::paint_backdrop(ui);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new("OFFLINE COPY")
                    .heading()
                    .color(theme::CYAN),
            );
            ui.label(
                RichText::new("mirror any site :: capture logins :: download videos")
                    .text_style(egui::TextStyle::Small)
                    .color(theme::TEXT_WEAK),
            );
        });
    });
    let hr = ui
        .allocate_exact_size(Vec2::new(ui.available_width(), 3.0), Sense::hover())
        .0;
    theme::neon_line(ui.painter(), hr, theme::CYAN);
    ui.add_space(6.0);
}

pub fn launch() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([940.0, 720.0])
            .with_min_inner_size([640.0, 480.0])
            .with_title("OFFLINE COPY // neon")
            .with_icon(crate::icon::app_icon()),
        ..Default::default()
    };
    eframe::run_native("Offline Copy", options, Box::new(|cc| {
        crate::theme::apply(&cc.egui_ctx);
        Box::<App>::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Rect, Shape};

    /// Lay the app out without a window and return every text with its place.
    fn texts(app: &mut App, size: Vec2) -> Vec<(String, Rect)> {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        frame(&ctx, size, vec![], |ctx| app.show(ctx));
        frame(&ctx, size, vec![], |ctx| app.show(ctx));
        frame(&ctx, size, vec![], |ctx| app.show(ctx))
    }

    /// Run one frame with the given input and return the texts it drew.
    fn frame(
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
        ui: impl FnOnce(&egui::Context),
    ) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, ui).shapes;
        out.into_iter()
            .filter_map(|c| match c.shape {
                Shape::Text(t) => {
                    Some((t.galley.text().to_string(), t.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect()
    }

    #[track_caller]
    fn assert_fits(app: &mut App, size: Vec2, labels: &[&str]) {
        let texts = texts(app, size);
        let mut placed: Vec<(&str, Rect)> = Vec::new();
        for label in labels {
            let (_, r) = texts
                .iter()
                .find(|(t, _)| t.contains(label) && !t.starts_with("name=value"))
                .unwrap_or_else(|| panic!("{label} not drawn at {size:?}"));
            // 12 px window margin, and buttons have 18 px padding around the text
            assert!(
                r.left() >= 12.0 && r.right() <= size.x - 11.5,
                "{label} spans {:?} in a {} px wide window",
                r.x_range(),
                size.x
            );
            for (other, o) in &placed {
                assert!(!r.intersects(*o), "{label} overlaps {other} at {size:?}");
            }
            placed.push((label, *r));
        }
    }

    #[track_caller]
    fn assert_level(app: &mut App, size: Vec2, a: &str, b: &str) {
        let texts = texts(app, size);
        let y = |l: &str| texts.iter().find(|(t, _)| t == l).unwrap().1.center().y;
        assert!((y(a) - y(b)).abs() <= 2.0, "{a} at {}, {b} at {}", y(a), y(b));
    }

    const SIZES: [Vec2; 3] = [vec2(940.0, 720.0), vec2(1400.0, 900.0), vec2(640.0, 480.0)];

    #[test]
    fn mirror_tab_fits_the_window() {
        for size in SIZES {
            let mut app = App { bytes: 123_456_789, ..App::default() };
            let labels = ["Browse...", "LOGIN+CAPTURE", "INITIATE", "ABORT", "PAGES 0000"];
            assert_fits(&mut app, size, &labels);
            assert_level(&mut app, size, "OUTPUT DIR", "Browse...");
            assert_level(&mut app, size, "COOKIES", "LOGIN+CAPTURE");
            app.with_videos = true;
            assert_fits(&mut app, size, &["limit count to", "auto-detect", "PAGES 0000"]);
            app.capturing = true;
            assert_fits(&mut app, size, &["INITIATE", "ABORT", "DONE", "PAGES 0000"]);
        }
    }

    #[test]
    fn download_tab_fits_the_window() {
        for size in SIZES {
            let mut app = App { tab: Tab::Download, dl_running: true, ..App::default() };
            app.dl_percent = Some(100.0);
            let labels = ["Browse...", "MP3 (audio only)", "see HELP", "CANCEL", "downloading 100"];
            assert_fits(&mut app, size, &labels);
        }
    }

    /// Press and release the mouse on the last thing labelled `label`.
    fn click(label: &str, mut show: impl FnMut(&egui::Context)) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut texts = Vec::new();
        for _ in 0..3 {
            texts = frame(&ctx, SIZES[0], vec![], &mut show);
        }
        let at = texts.iter().rfind(|(t, _)| t == label).expect(label).1.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&ctx, SIZES[0], vec![egui::Event::PointerMoved(at)], &mut show);
        frame(&ctx, SIZES[0], vec![button(true)], &mut show);
        frame(&ctx, SIZES[0], vec![button(false)], &mut show);
    }

    #[test]
    fn neon_button_reports_clicks_only_when_enabled() {
        for enabled in [true, false] {
            let mut clicked = false;
            click("GO", |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    clicked |= theme::neon_button(ui, "GO", theme::CYAN, enabled).clicked();
                });
            });
            assert_eq!(clicked, enabled, "enabled: {enabled}");
        }
    }

    #[test]
    fn greyed_out_buttons_do_nothing() {
        let link = || "https://fake/video".to_string();
        let idle = |tab| App { tab, url: link(), ..App::default() };
        let busy = |tab| App { dl_running: true, dl_url: link(), ..idle(tab) };
        for (mut app, label) in [
            (idle(Tab::Download), "CANCEL"),
            (idle(Tab::Mirror), "ABORT"),
            (busy(Tab::Mirror), "ABORT"),
            (busy(Tab::Mirror), "INITIATE"),
            (busy(Tab::Mirror), "LOGIN+CAPTURE"),
            (busy(Tab::Download), "DOWNLOAD"),
        ] {
            click(label, |ctx| app.show(ctx));
            assert_eq!(app.log, Vec::<String>::new(), "{label}");
            assert_eq!(app.error, None, "{label}");
            assert!(!app.running && !app.capturing && app.rx.is_none(), "{label}");
            assert!(!app.stop.load(Ordering::Relaxed), "{label}");
            assert!(!app.dl_stop.load(Ordering::Relaxed), "{label}");
        }
    }

    /// Deliver `event` to a running app; return it and the texts it then shows.
    fn shown_after(event: Event, tab: Tab) -> (App, Vec<String>) {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(event).unwrap();
        let mut app = App { tab, rx: Some(rx), dl_running: true, ..App::default() };
        let texts = texts(&mut app, SIZES[0]).into_iter().map(|(t, _)| t).collect();
        (app, texts)
    }

    #[test]
    fn a_cancelled_download_is_not_shown_as_failed() {
        let (app, texts) = shown_after(Event::DownloadDone(Err("cancelled".into())), Tab::Download);
        assert!(texts.iter().any(|t| t == "CANCELLED"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("FAILED") || t.contains("ERROR")), "{texts:?}");
        assert_eq!(app.log, ["CANCELLED"]);
        assert_eq!(app.dl_result.unwrap().1, theme::AMBER);

        let e = "ERROR: no such video";
        let (app, texts) = shown_after(Event::DownloadDone(Err(e.into())), Tab::Download);
        assert!(texts.iter().any(|t| t == "FAILED: ERROR: no such video"), "{texts:?}");
        assert_eq!(app.log, ["ERROR ERROR: no such video"]);
        assert_eq!(app.dl_result.unwrap().1, theme::RED);
    }

    #[test]
    fn a_mirror_aborted_before_the_first_page_is_not_shown_as_failed() {
        let e = "cancelled before anything was saved";
        let (app, _) = shown_after(Event::Finished(Err(e.into())), Tab::Mirror);
        assert_eq!(app.log, ["CANCELLED before anything was saved"]);
        assert_eq!(app.summary.as_deref(), Some("CANCELLED before anything was saved"));
    }

    #[test]
    fn cancel_and_abort_stop_a_running_operation() {
        let mut app = App { tab: Tab::Download, dl_running: true, ..App::default() };
        click("CANCEL", |ctx| app.show(ctx));
        assert!(app.dl_stop.load(Ordering::Relaxed));
        assert_eq!(app.log.len(), 1);

        let mut app = App { running: true, ..App::default() };
        click("ABORT", |ctx| app.show(ctx));
        assert!(app.stop.load(Ordering::Relaxed));
        assert_eq!(app.log.len(), 1);
    }
}