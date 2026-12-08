use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui;
use egui::{Align, Color32, Grid, Layout, RichText, ScrollArea, Sense, Vec2};

use crate::crawler::Event;
use crate::pipeline::{self, Params};
use crate::theme;

const MAX_LOG_LINES: usize = 4000;

pub struct App {
    // form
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
    show_advanced: bool,

    // run state
    running: bool,
    stop: Arc<AtomicBool>,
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
            show_advanced: false,
            running: false,
            stop: Arc::new(AtomicBool::new(false)),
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

impl App {
    fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > MAX_LOG_LINES {
            let drop = self.log.len() - MAX_LOG_LINES;
            self.log.drain(0..drop);
        }
    }

    fn build_params(&self) -> Result<Params, String> {
        if self.url.trim().is_empty() {
            return Err("Enter an entry URL first.".into());
        }
        if self.running {
            return Err("A run is already in progress.".into());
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
            quiet: true,
        })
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
                Ok(s) => {
                    let _ = tx.send(Event::Finished(Ok(s.text())));
                }
                Err(e) => {
                    let _ = tx.send(Event::Finished(Err(format!("{e:#}"))));
                }
            }
        });
    }
}

// ---------------------------------------------------------------- view

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        let mut done = false;
        for ev in events {
            match ev {
                Event::Line(line) => self.push_log(line),
                Event::Phase(p) => {
                    self.phase = p.to_string();
                    self.push_log(format!("--- {p} ---"));
                }
                Event::Progress { pages, assets, bytes } => {
                    self.pages = pages;
                    self.assets = assets;
                    self.bytes = bytes;
                }
                Event::Finished(text) => {
                    done = true;
                    match text {
                        Ok(t) => {
                            self.push_log("==== done ====".into());
                            self.summary = Some(t);
                        }
                        Err(e) => {
                            self.push_log(format!("ERROR {e}"));
                            self.summary = Some(format!("FAILED: {e}"));
                        }
                    }
                }
            }
        }
        if done {
            self.running = false;
            self.rx = None;
        }
        if self.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }

        // top banner
        egui::TopBottomPanel::top("banner").frame(egui::Frame::none().fill(theme::PANEL)).show(ctx, |ui| {
            paint_banner(ui);
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG).inner_margin(12.0))
            .show(ctx, |ui| {
                theme::paint_backdrop(ui);

                // ---- form ----
                ui.horizontal(|ui| {
                    ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("TARGET URL").color(theme::CYAN_DIM)));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.url)
                            .hint_text("https://example.com/api/vault/enter?t=...")
                            .desired_width(ui.available_width() - 8.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    if !self.running && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.start();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("OUTPUT DIR").color(theme::CYAN_DIM)));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.output)
                            .hint_text("default: ./offline-<host>")
                            .desired_width(ui.available_width() - 110.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    if ui.add_enabled(!self.running, egui::Button::new("Browse...")).clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.output = dir.to_string_lossy().to_string();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("COOKIES").color(theme::CYAN_DIM)));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cookie)
                            .hint_text("name=value; name2=value2   (token links usually need none)")
                            .desired_width(ui.available_width() - 8.0)
                            .font(egui::TextStyle::Monospace),
                    );
                });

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
                                .desired_width(240.0)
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

                // ---- action row ----
                ui.horizontal(|ui| {
                    if theme::neon_button(ui, "INITIATE", theme::CYAN, !self.running).clicked() {
                        self.start();
                    }
                    if theme::neon_button(ui, "ABORT", theme::MAGENTA, self.running).clicked() {
                        self.stop.store(true, Ordering::Relaxed);
                        self.push_log("CANCELLED - stop requested...".into());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mb = self.bytes as f64 / 1024.0 / 1024.0;
                        ui.label(
                            RichText::new(format!("PAGES {:04}  ASSETS {:04}  {mb:7.1} MB", self.pages, self.assets))
                                .color(theme::CYAN)
                                .text_style(egui::TextStyle::Monospace),
                        );
                    });
                });

                if self.running {
                    theme::neon_progress(ui, theme::CYAN);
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

                ui.add_space(4.0);

                // ---- log ----
                ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                    if self.log.is_empty() {
                        ui.label(
                            RichText::new(">> standby - paste an entry URL and press INITIATE")
                                .color(theme::TEXT_WEAK),
                        );
                    }
                    for line in &self.log {
                        ui.monospace(RichText::new(line).color(theme::log_color(line)));
                    }
                });

                // slow scanline sweep while a run is active
                if self.running {
                    let rect = ui.max_rect();
                    let t = ((ui.input(|i| i.time) % 7.0) / 7.0) as f32;
                    let y = rect.top() + t * rect.height();
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                        egui::Stroke::new(1.5, Color32::from_rgba_unmultiplied(0, 229, 255, 26)),
                    );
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
                RichText::new("web mirroring unit :: token & cookie authorized")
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
            .with_title("OFFLINE COPY // neon")
            .with_icon(crate::icon::app_icon()),
        ..Default::default()
    };
    eframe::run_native("Offline Copy", options, Box::new(|cc| {
        crate::theme::apply(&cc.egui_ctx);
        Box::<App>::default()
    }))
}
