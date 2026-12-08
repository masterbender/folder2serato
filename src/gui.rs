//! Small window: list of synced folders, add/remove, sync button, log.

use crate::serato;
use crate::state::State;
use crate::sync::{self, Options, SyncError};
use eframe::egui;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

enum Msg {
    Log(String),
    Done { state: State, result: Result<usize, SyncError>, relaunch: bool },
}

enum Dialog {
    None,
    ConfirmQuit { app: String, job: Job },
    ConfirmForce { text: String, job: Job },
    ConfirmRemove { root: String },
    Error(String),
}

#[derive(Clone)]
struct Job {
    targets: Vec<String>,
    remove: Vec<String>,
    force: bool,
    quit_serato: bool,
}

pub struct App {
    state: State,
    names: HashMap<String, String>, // crate name edit buffers
    log: Vec<String>,
    busy: bool,
    rx: Option<Receiver<Msg>>,
    serato: Arc<Mutex<Option<String>>>, // running Serato app, polled in background
    dialog: Dialog,
    last_job: Option<Job>,
}

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("folder2serato")
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([520.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native("folder2serato", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let serato = Arc::new(Mutex::new(serato::running_app()));
        {
            let (serato, ctx) = (serato.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(2));
                let now = serato::running_app();
                let mut cur = serato.lock().unwrap();
                if *cur != now {
                    *cur = now;
                    ctx.request_repaint();
                }
            });
        }
        App {
            state: State::load(),
            names: HashMap::new(),
            log: vec![format!("State: {}", crate::state::state_file().display())],
            busy: false,
            rx: None,
            serato,
            dialog: Dialog::None,
            last_job: None,
        }
    }

    fn serato_running(&self) -> Option<String> {
        self.serato.lock().unwrap().clone()
    }

    /// Start a sync job, asking first if Serato has to be quit.
    fn request(&mut self, job: Job) {
        if self.busy {
            return;
        }
        if let (Some(app), false) = (self.serato_running(), job.quit_serato) {
            self.dialog = Dialog::ConfirmQuit { app, job };
            return;
        }
        self.start(job);
    }

    fn start(&mut self, job: Job) {
        let (tx, rx): (Sender<Msg>, Receiver<Msg>) = channel();
        let mut state = self.state.clone(); // the window keeps showing its copy
        self.last_job = Some(job.clone());
        self.busy = true;
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let log = |s: String| {
                let _ = tx.send(Msg::Log(s));
            };
            let mut relaunch = false;
            if job.quit_serato && serato::running_app().is_some() {
                log("Quitting Serato (it saves its library on quit)…".into());
                if !serato::quit_app() {
                    let _ = tx.send(Msg::Done {
                        state,
                        result: Err(SyncError::AppRunning("Serato did not quit in time.".into())),
                        relaunch,
                    });
                    return;
                }
                relaunch = true;
            }
            let opts = Options { force: job.force, ..Default::default() };
            let mut logf = |s: String| log(s);
            let result = sync::run(&mut state, &job.targets, &job.remove, opts, &mut logf);
            let _ = tx.send(Msg::Done { state, result, relaunch });
        });
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        let mut finished = None;
        for msg in rx.try_iter() {
            match msg {
                Msg::Log(s) => self.log.push(s),
                Msg::Done { state, result, relaunch } => finished = Some((state, result, relaunch)),
            }
        }
        if let Some((state, result, relaunch)) = finished {
            self.state = state;
            self.busy = false;
            self.rx = None;
            match result {
                Ok(_) if relaunch => {
                    self.log.push("Starting Serato again…".into());
                    serato::launch_app();
                }
                Ok(_) => {}
                Err(SyncError::Unexported { dir, count }) => {
                    let e = SyncError::Unexported { dir, count };
                    self.log.push(format!("! {e}"));
                    self.dialog = Dialog::ConfirmForce { text: e.to_string(), job: self.retry_forced() };
                }
                Err(e) => {
                    self.log.push(format!("! {e}"));
                    self.dialog = Dialog::Error(e.to_string());
                }
            }
        }
        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// The job that was blocked by unsaved Serato changes, with `force` set.
    fn retry_forced(&self) -> Job {
        let job = self.last_job.clone()
            .unwrap_or(Job { targets: vec![], remove: vec![], force: false, quit_serato: false });
        Job { force: true, quit_serato: false, ..job }
    }

    fn add_folders(&mut self) {
        let Some(folders) = rfd::FileDialog::new()
            .set_title("Choose folders or drives to sync to Serato")
            .pick_folders()
        else {
            return;
        };
        let mut added = vec![];
        for f in folders {
            match self.state.add_root(&f) {
                Ok(root) => added.push(root),
                Err(e) => self.log.push(format!("! {}: {e}", f.display())),
            }
        }
        let _ = self.state.save();
        if !added.is_empty() {
            self.request(Job { targets: added, remove: vec![], force: false, quit_serato: false });
        }
    }

    fn folder_list(&mut self, ui: &mut egui::Ui) {
        if self.state.roots.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("No folders yet").size(18.0));
                ui.label("Add a folder or a whole drive. Every sub folder becomes a crate in Serato.");
            });
            return;
        }
        let mut changed = false;
        let mut remove = None;
        let busy = self.busy;
        let roots: Vec<String> = self.state.roots.keys().cloned().collect();
        for root in roots {
            let connected = Path::new(&root).is_dir();
            let r = self.state.roots.get_mut(&root).unwrap();
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&root).strong());
                            if !connected {
                                ui.colored_label(egui::Color32::from_rgb(200, 80, 60), "not connected");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Top crate:");
                            let buf = self.names.entry(root.clone()).or_insert_with(|| r.name.clone());
                            let resp = ui.add_enabled(!busy, egui::TextEdit::singleline(buf).desired_width(180.0));
                            if resp.lost_focus() {
                                let new = serato::sanitize_crate_name(buf);
                                *buf = new.clone();
                                if new != r.name {
                                    r.name = new;
                                    changed = true;
                                }
                            }
                            if ui.add_enabled(!busy, egui::Checkbox::new(&mut r.include_subfolder_tracks,
                                "parent crates include sub folder tracks")).changed()
                            {
                                changed = true;
                            }
                        });
                        let synced = if r.last_sync == 0 {
                            "not synced yet".to_string()
                        } else {
                            format!("{} folders · {} tracks · synced {}", r.folder_count, r.track_count, ago(r.last_sync))
                        };
                        ui.label(egui::RichText::new(synced).weak());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Remove")).clicked() {
                            remove = Some(root.clone());
                        }
                    });
                });
            });
        }
        if changed {
            let _ = self.state.save();
        }
        if let Some(root) = remove {
            self.dialog = Dialog::ConfirmRemove { root };
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut close = false;
        let mut run = None;
        match &self.dialog {
            Dialog::None => {}
            Dialog::ConfirmQuit { app, job } => {
                modal(ctx, "quit", |ui| {
                    ui.heading(format!("{app} is running"));
                    ui.label("Serato has to be closed while syncing. It will be quit normally (it saves \
                              its library) and started again afterwards.");
                    ui.horizontal(|ui| {
                        if ui.button(format!("Quit {app} & sync")).clicked() {
                            run = Some(Job { quit_serato: true, ..job.clone() });
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmForce { text, job } => {
                modal(ctx, "force", |ui| {
                    ui.heading("Serato has unsaved changes");
                    ui.label(text);
                    ui.horizontal(|ui| {
                        if ui.button("Sync anyway").clicked() {
                            run = Some(job.clone());
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::ConfirmRemove { root } => {
                modal(ctx, "remove", |ui| {
                    ui.heading("Remove folder?");
                    ui.label(format!("{root}\n\nIts crates are removed from Serato. Your music files are not touched."));
                    ui.horizontal(|ui| {
                        if ui.button("Remove").clicked() {
                            run = Some(Job { targets: vec![], remove: vec![root.clone()], force: false, quit_serato: false });
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::Error(text) => {
                modal(ctx, "error", |ui| {
                    ui.heading("Sync failed");
                    ui.label(text);
                    if ui.button("OK").clicked() {
                        close = true;
                    }
                });
            }
        }
        if let Some(job) = run {
            self.dialog = Dialog::None;
            self.request(job);
        } else if close {
            self.dialog = Dialog::None;
        }
    }
}

fn modal(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Modal::new(egui::Id::unique(id)).show(ctx, |ui| {
        ui.set_max_width(420.0);
        add(ui);
    });
}

fn ago(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(ts);
    match now - ts {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86400 => format!("{} h ago", s / 3600),
        s => format!("{} days ago", s / 86400),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.poll_worker(ctx);

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading("Synced folders");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match self.serato_running() {
                    Some(app) => {
                        ui.colored_label(egui::Color32::from_rgb(230, 150, 40), format!("● {app} running"));
                    }
                    None => {
                        ui.colored_label(egui::Color32::from_rgb(80, 170, 90), "● Serato closed");
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::Panel::bottom("bottom").resizable(true).default_size(150.0).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, egui::Button::new("➕ Add folder…")).clicked() {
                    self.add_folders();
                }
                let sync = egui::Button::new(egui::RichText::new("⟳ Sync now").strong());
                if ui.add_enabled(!self.busy && !self.state.roots.is_empty(), sync).clicked() {
                    self.request(Job { targets: vec![], remove: vec![], force: false, quit_serato: false });
                }
                if self.busy {
                    ui.spinner();
                }
                if serato::can_launch() && self.serato_running().is_none() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!self.busy, egui::Button::new("Start Serato")).clicked() {
                            serato::launch_app();
                        }
                    });
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                for line in &self.log {
                    ui.label(egui::RichText::new(line).monospace().size(11.0));
                }
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.folder_list(ui));
        });

        self.dialogs(ctx);
    }
}
