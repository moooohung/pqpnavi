//! Plain, responsive eframe/egui desktop window for extracting KakaoNavi voices.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, RichText};

use crate::adb::{
    DeviceFilter, discover_emulator_ports, discover_emulator_roots, find_adb, is_emulator_serial, probe_devices,
    pull_from_device,
};
use crate::archive::{ExtractedBundle, collect_from_paths};
use crate::output::detect_mod_dir;
use crate::{ExtractReport, strings, write_selected};

/// Pre-populated UI states used for verification screenshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoState {
    Found,
    Running,
    Done,
    Unauthorized,
}

#[derive(Clone, Debug)]
pub struct GuiLaunchOptions {
    pub search_roots: Vec<PathBuf>,
    pub initial_inputs: Vec<PathBuf>,
    pub initial_target: Option<PathBuf>,
    pub demo_state: Option<DemoState>,
    pub screenshot_path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum SourceEntry {
    Device { serial: String, state: String, is_emulator: bool },
    Local { path: PathBuf },
}

impl SourceEntry {
    fn label(&self) -> String {
        match self {
            SourceEntry::Device { serial, state, is_emulator } => {
                let kind =
                    if *is_emulator { strings::SOURCE_DEVICE_EMU_HINT } else { strings::SOURCE_DEVICE_PHONE_HINT };
                let state_text = match state.as_str() {
                    "device" => strings::SOURCE_DEVICE_READY,
                    "unauthorized" => strings::SOURCE_DEVICE_UNAUTHORIZED,
                    _ => strings::SOURCE_DEVICE_OFFLINE,
                };
                format!("{kind} · {serial} ({state_text})")
            }
            SourceEntry::Local { path } => format!("{} · {}", strings::SOURCE_LOCAL_FILE, path.display()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceState {
    Ready,
    AlreadyExists,
    NotDownloaded,
    Unreadable,
}

#[derive(Clone, Debug)]
struct VoiceRow {
    id: String,
    display_name: String,
    state: VoiceState,
    selected: bool,
}

#[derive(Clone, Debug)]
struct DoneSummary {
    written_voices: usize,
    overwritten_voices: usize,
    skipped_voices: usize,
    written_effects: usize,
    target_voices_dir: PathBuf,
}

#[derive(Clone, Debug)]
pub enum ScanSource {
    Device { serial: String, state: String },
    LocalPaths(Vec<PathBuf>),
}

pub enum WorkerEvent {
    Progress { current: usize, total: usize, label: String },
    SourcesRefreshed { adb_path: Option<PathBuf>, sources: Vec<SourceEntry> },
    ScanFinished { bundle: ExtractedBundle, notices: Vec<String>, unrooted_device: bool },
    ScanCancelled,
    ExtractFinished { report: ExtractReport, target_voices_dir: PathBuf, cancelled: bool },
    Error { title: String, detail: String },
}

enum AppPhase {
    Idle,
    Scanning,
    Extracting { current: usize, total: usize, label: String },
    Cancelled,
    Done(DoneSummary),
    Error { title: String, detail: String },
}

pub struct VoiceExtractApp {
    search_roots: Vec<PathBuf>,
    adb_path: Option<PathBuf>,
    sources: Vec<SourceEntry>,
    bundle: Option<Arc<Mutex<ExtractedBundle>>>,
    rows: Vec<VoiceRow>,
    effects_found: Vec<String>,
    notices: Vec<String>,
    target_dir: String,
    target_auto_detected: bool,
    overwrite: bool,
    phase: AppPhase,
    worker_rx: Option<Receiver<WorkerEvent>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    screenshot_path: Option<PathBuf>,
    screenshot_requested: bool,
    screenshot_done: Arc<AtomicBool>,
    frame_count: u32,
}

impl VoiceExtractApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: GuiLaunchOptions) -> Self {
        install_korean_font(&cc.egui_ctx);

        let detected = opts.initial_target.or_else(|| detect_mod_dir(&opts.search_roots));
        let target_auto_detected = detected.is_some();
        let target_dir = detected
            .unwrap_or_else(|| opts.search_roots.first().cloned().unwrap_or_else(|| PathBuf::from(".")).join("PqpNavi"))
            .to_string_lossy()
            .into_owned();

        let mut app = Self {
            search_roots: opts.search_roots,
            adb_path: None,
            sources: Vec::new(),
            bundle: None,
            rows: Vec::new(),
            effects_found: Vec::new(),
            notices: Vec::new(),
            target_dir,
            target_auto_detected,
            overwrite: false,
            phase: AppPhase::Idle,
            worker_rx: None,
            cancel_flag: None,
            screenshot_path: opts.screenshot_path,
            screenshot_requested: false,
            screenshot_done: Arc::new(AtomicBool::new(false)),
            frame_count: 0,
        };

        if let Some(demo) = opts.demo_state {
            app.apply_demo_state(demo);
        } else {
            for path in opts.initial_inputs {
                app.sources.push(SourceEntry::Local { path });
            }
            app.refresh_sources();
        }

        app
    }

    fn apply_demo_state(&mut self, state: DemoState) {
        self.target_dir = r"F:\Games\GTA IV\plugins\PqpNavi".to_string();
        self.target_auto_detected = true;
        self.effects_found = vec!["snd_0".into(), "snd_3".into(), "snd_5".into()];

        match state {
            DemoState::Found => {
                self.sources = vec![
                    SourceEntry::Device { serial: "127.0.0.1:7555".into(), state: "device".into(), is_emulator: true },
                    SourceEntry::Local { path: PathBuf::from(r"D:\Downloads\KakaoNavi.apkm") },
                ];
                self.rows = sample_voice_rows();
                self.notices = vec![strings::missing_voice_hint(1)];
                self.phase = AppPhase::Idle;
            }
            DemoState::Running => {
                self.sources = vec![SourceEntry::Device {
                    serial: "127.0.0.1:7555".into(),
                    state: "device".into(),
                    is_emulator: true,
                }];
                self.rows = sample_voice_rows();
                self.phase = AppPhase::Extracting { current: 2, total: 5, label: "유나 (snd_yuna)".into() };
            }
            DemoState::Done => {
                self.sources = vec![SourceEntry::Device {
                    serial: "127.0.0.1:7555".into(),
                    state: "device".into(),
                    is_emulator: true,
                }];
                self.rows = sample_voice_rows();
                for row in &mut self.rows {
                    if row.state == VoiceState::Ready {
                        row.state = VoiceState::AlreadyExists;
                        row.selected = false;
                    }
                }
                self.phase = AppPhase::Done(DoneSummary {
                    written_voices: 2,
                    overwritten_voices: 0,
                    skipped_voices: 1,
                    written_effects: 3,
                    target_voices_dir: PathBuf::from(r"F:\Games\GTA IV\plugins\PqpNavi\voices"),
                });
            }
            DemoState::Unauthorized => {
                self.sources = vec![SourceEntry::Device {
                    serial: "R3CM9012345".into(),
                    state: "unauthorized".into(),
                    is_emulator: false,
                }];
                self.rows.clear();
                self.effects_found.clear();
                self.phase = AppPhase::Error {
                    title: strings::SOURCE_DEVICE_UNAUTHORIZED.into(),
                    detail: strings::ERROR_UNAUTHORIZED_DETAIL.into(),
                };
            }
        }
    }

    fn refresh_sources(&mut self) {
        if self.worker_rx.is_some() {
            return;
        }
        let local_paths: Vec<PathBuf> = self
            .sources
            .iter()
            .filter_map(|s| match s {
                SourceEntry::Local { path } => Some(path.clone()),
                SourceEntry::Device { .. } => None,
            })
            .collect();
        let search_roots = self.search_roots.clone();
        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);
        self.cancel_flag = None;
        self.phase = AppPhase::Scanning;

        thread::spawn(move || {
            let adb_path = find_adb(None);
            let mut updated = Vec::new();
            if let Some(adb) = &adb_path {
                let emu_addrs = discover_emulator_ports(&discover_emulator_roots());
                if let Ok(devices) = probe_devices(adb, &emu_addrs) {
                    for d in devices {
                        let is_emulator = is_emulator_serial(&d.serial);
                        updated.push(SourceEntry::Device { serial: d.serial, state: d.state, is_emulator });
                    }
                }
            }
            for root in &search_roots {
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.filter_map(Result::ok) {
                        let path = entry.path();
                        if !path.is_file() {
                            continue;
                        }
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                        if matches!(ext.as_str(), "apk" | "apkm" | "xapk") && !local_paths.contains(&path) {
                            updated.push(SourceEntry::Local { path });
                        }
                    }
                }
            }
            for p in local_paths {
                if !updated.iter().any(|s| matches!(s, SourceEntry::Local { path } if path == &p)) {
                    updated.push(SourceEntry::Local { path: p });
                }
            }
            let _ = tx.send(WorkerEvent::SourcesRefreshed { adb_path, sources: updated });
        });
    }

    fn start_scan(&mut self, source: ScanSource) {
        if self.worker_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let adb_path = self.adb_path.clone();
        self.worker_rx = Some(rx);
        self.cancel_flag = Some(cancel.clone());
        self.phase = AppPhase::Scanning;
        self.notices.clear();

        thread::spawn(move || {
            let ev = run_scan_worker(source, adb_path.as_deref(), &cancel);
            let _ = tx.send(ev);
        });
    }

    fn start_extract(&mut self) {
        let target = self.target_dir.trim().to_string();
        if target.is_empty() {
            self.phase =
                AppPhase::Error { title: strings::ERROR_TITLE.into(), detail: strings::ERROR_EMPTY_TARGET.into() };
            return;
        }
        let selected_ids: Vec<String> = self
            .rows
            .iter()
            .filter(|r| r.selected && matches!(r.state, VoiceState::Ready | VoiceState::AlreadyExists))
            .map(|r| r.id.clone())
            .collect();
        if selected_ids.is_empty() {
            self.phase =
                AppPhase::Error { title: strings::ERROR_TITLE.into(), detail: strings::ERROR_NO_VOICE_SELECTED.into() };
            return;
        }
        let Some(bundle_arc) = self.bundle.clone() else {
            return;
        };

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let overwrite = self.overwrite;
        let target_path = PathBuf::from(&target);
        let total = selected_ids.len() + self.effects_found.len();
        self.worker_rx = Some(rx);
        self.cancel_flag = Some(cancel.clone());
        self.phase = AppPhase::Extracting { current: 0, total, label: String::new() };

        thread::spawn(move || {
            let guard = bundle_arc.lock().unwrap_or_else(|e| e.into_inner());
            let mut cancelled = false;
            let result = write_selected(&guard, &selected_ids, &target_path, overwrite, &mut |cur, tot, label| {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    return false;
                }
                let _ = tx.send(WorkerEvent::Progress { current: cur, total: tot, label: label.to_string() });
                true
            });
            match result {
                Ok(report) => {
                    let _ = tx.send(WorkerEvent::ExtractFinished {
                        report,
                        target_voices_dir: target_path.join("voices"),
                        cancelled,
                    });
                }
                Err(detail) => {
                    let _ = tx.send(WorkerEvent::Error { title: strings::ERROR_TITLE.into(), detail });
                }
            }
        });
    }

    fn rebuild_rows(&mut self, bundle: &ExtractedBundle, unrooted_device: bool) {
        let target_voices = Path::new(self.target_dir.trim()).join("voices");
        let mut rows = Vec::new();

        for id in bundle.voices.keys() {
            let exists = target_voices.join(format!("{id}.dlc")).is_file();
            let state = if exists { VoiceState::AlreadyExists } else { VoiceState::Ready };
            rows.push(VoiceRow {
                id: id.clone(),
                display_name: bundle.names.get(id).cloned().unwrap_or_else(|| id.clone()),
                state,
                selected: !exists || self.overwrite,
            });
        }
        for (id, name) in bundle.missing_from_catalog() {
            rows.push(VoiceRow { id, display_name: name, state: VoiceState::NotDownloaded, selected: false });
        }
        if unrooted_device {
            rows.push(VoiceRow {
                id: String::new(),
                display_name: strings::ROW_DOWNLOADED_IN_APP.to_string(),
                state: VoiceState::Unreadable,
                selected: false,
            });
        }
        for skipped in &bundle.skipped {
            rows.push(VoiceRow {
                id: String::new(),
                display_name: skipped.clone(),
                state: VoiceState::Unreadable,
                selected: false,
            });
        }

        self.rows = rows;
        self.effects_found = bundle.effects.keys().cloned().collect();
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(rx) = &self.worker_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => events.push(ev),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        let mut finished = false;
        for ev in events {
            match ev {
                WorkerEvent::Progress { current, total, label } => {
                    self.phase = AppPhase::Extracting { current, total, label };
                }
                WorkerEvent::SourcesRefreshed { adb_path, sources } => {
                    self.adb_path = adb_path;
                    self.sources = sources;
                    self.phase = AppPhase::Idle;
                    finished = true;
                }
                WorkerEvent::ScanFinished { bundle, notices, unrooted_device } => {
                    self.rebuild_rows(&bundle, unrooted_device);
                    self.notices = notices;
                    self.bundle = Some(Arc::new(Mutex::new(bundle)));
                    self.phase = AppPhase::Idle;
                    finished = true;
                }
                WorkerEvent::ScanCancelled => {
                    self.phase = AppPhase::Cancelled;
                    finished = true;
                }
                WorkerEvent::ExtractFinished { report, target_voices_dir, cancelled } => {
                    if cancelled {
                        self.phase = AppPhase::Cancelled;
                    } else {
                        self.phase = AppPhase::Done(DoneSummary {
                            written_voices: report.written_voices.len(),
                            overwritten_voices: report.overwritten_voices.len(),
                            skipped_voices: report.skipped_existing_voices.len(),
                            written_effects: report.written_effects.len(),
                            target_voices_dir,
                        });
                    }
                    let written: HashSet<&str> = report
                        .written_voices
                        .iter()
                        .chain(report.overwritten_voices.iter())
                        .chain(report.skipped_existing_voices.iter())
                        .map(String::as_str)
                        .collect();
                    for row in &mut self.rows {
                        if written.contains(row.id.as_str()) {
                            row.state = VoiceState::AlreadyExists;
                            row.selected = false;
                        }
                    }
                    finished = true;
                }
                WorkerEvent::Error { title, detail } => {
                    self.phase = AppPhase::Error { title, detail };
                    finished = true;
                }
            }
        }
        if disconnected && !finished {
            if self.cancel_flag.as_ref().is_some_and(|f| f.load(Ordering::Relaxed)) {
                self.phase = AppPhase::Cancelled;
            } else {
                self.phase = AppPhase::Error {
                    title: strings::ERROR_TITLE.into(),
                    detail: "작업이 예기치 않게 종료되었습니다.".into(),
                };
            }
            finished = true;
        }
        if finished {
            self.worker_rx = None;
            self.cancel_flag = None;
        } else if self.worker_rx.is_some() {
            ctx.request_repaint();
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let mut paths = Vec::new();
        for file in dropped {
            let path = file.path().to_path_buf();
            let exists = self.sources.iter().any(|s| matches!(s, SourceEntry::Local { path: p } if p == &path));
            if !exists {
                self.sources.push(SourceEntry::Local { path: path.clone() });
            }
            paths.push(path);
        }
        self.start_scan(ScanSource::LocalPaths(paths));
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        if let Some(out_path) = self.screenshot_path.clone() {
            if self.screenshot_done.load(Ordering::Relaxed) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.frame_count += 1;
            if !self.screenshot_requested && self.frame_count >= 5 {
                self.screenshot_requested = true;
                let done = self.screenshot_done.clone();
                let ctx_clone = ctx.clone();
                let callback = egui::ScreenshotCallback::new(move |color_image| {
                    let [w, h] = color_image.resolution();
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for c in color_image.pixels() {
                        rgba.extend_from_slice(&[c.r(), c.g(), c.b(), c.a()]);
                    }
                    let _ = save_rgba_png(&out_path, w as u32, h as u32, &rgba);
                    done.store(true, Ordering::Relaxed);
                    ctx_clone.request_repaint();
                });
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for VoiceExtractApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_worker(&ctx);
        self.handle_dropped_files(&ctx);
        self.handle_screenshot(&ctx);

        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(strings::WINDOW_TITLE);
            ui.label(RichText::new(strings::SUBTITLE).small().color(ui.visuals().weak_text_color()));
            ui.add_space(6.0);

            // 1. Sources
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong(strings::SECTION_SOURCES);
                let busy = self.worker_rx.is_some();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy, egui::Button::new(strings::BTN_REFRESH)).clicked() {
                        self.refresh_sources();
                    }
                    if ui.button(strings::BTN_PICK_FOLDER).clicked()
                        && let Some(dir) =
                            rfd::FileDialog::new().set_title(strings::DIALOG_PICK_FOLDER_TITLE).pick_folder()
                    {
                        if !self.sources.iter().any(|s| matches!(s, SourceEntry::Local { path } if path == &dir)) {
                            self.sources.push(SourceEntry::Local { path: dir.clone() });
                        }
                        self.start_scan(ScanSource::LocalPaths(vec![dir]));
                    }
                    if ui.button(strings::BTN_PICK_FILES).clicked()
                        && let Some(files) =
                            rfd::FileDialog::new().set_title(strings::DIALOG_PICK_FILES_TITLE).pick_files()
                        && !files.is_empty()
                    {
                        for f in &files {
                            if !self.sources.iter().any(|s| matches!(s, SourceEntry::Local { path } if path == f)) {
                                self.sources.push(SourceEntry::Local { path: f.clone() });
                            }
                        }
                        self.start_scan(ScanSource::LocalPaths(files));
                    }
                });
            });
            ui.label(RichText::new(strings::DROP_HINT).small().color(ui.visuals().weak_text_color()));

            if self.sources.is_empty() {
                ui.label(RichText::new(strings::SOURCE_EMPTY).color(ui.visuals().weak_text_color()));
            } else {
                let mut to_scan = None;
                let mut to_remove = None;
                for (idx, src) in self.sources.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let is_unauth = matches!(src, SourceEntry::Device { state, .. } if state == "unauthorized");
                        let text = if is_unauth {
                            RichText::new(src.label()).color(Color32::from_rgb(200, 120, 40))
                        } else {
                            RichText::new(src.label())
                        };
                        ui.label(text);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if matches!(src, SourceEntry::Local { .. })
                                && ui.button(strings::BTN_REMOVE_SOURCE).clicked()
                            {
                                to_remove = Some(idx);
                            }
                            let busy = self.worker_rx.is_some();
                            if ui.add_enabled(!busy, egui::Button::new(strings::BTN_SCAN_SOURCE)).clicked() {
                                to_scan = Some(src.clone());
                            }
                        });
                    });
                }
                if let Some(idx) = to_remove {
                    self.sources.remove(idx);
                }
                if let Some(src) = to_scan {
                    let scan_source = match src {
                        SourceEntry::Device { serial, state, .. } => ScanSource::Device { serial, state },
                        SourceEntry::Local { path } => ScanSource::LocalPaths(vec![path]),
                    };
                    self.start_scan(scan_source);
                }
            }
            let has_local_source = self.sources.iter().any(|s| matches!(s, SourceEntry::Local { .. }));
            let has_device_source = self.sources.iter().any(|s| matches!(s, SourceEntry::Device { .. }));
            if should_show_adb_missing_notice(self.adb_path.is_some(), has_local_source, has_device_source) {
                ui.label(RichText::new(strings::SOURCE_ADB_MISSING).small().color(Color32::from_rgb(180, 100, 40)));
            }

            ui.add_space(6.0);

            // 2. Voices
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong(strings::SECTION_VOICES);
                let ready = self.rows.iter().filter(|r| r.state == VoiceState::Ready).count();
                let missing = self.rows.iter().filter(|r| r.state == VoiceState::NotDownloaded).count();
                let selected = self.rows.iter().filter(|r| r.selected).count();
                if !self.rows.is_empty() {
                    ui.label(RichText::new(strings::selected_summary(selected, ready, missing)).small());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(strings::BTN_SELECT_NONE).clicked() {
                        for r in &mut self.rows {
                            r.selected = false;
                        }
                    }
                    if ui.button(strings::BTN_SELECT_ALL).clicked() {
                        for r in &mut self.rows {
                            if matches!(r.state, VoiceState::Ready | VoiceState::AlreadyExists) {
                                r.selected = true;
                            }
                        }
                    }
                });
            });

            egui::ScrollArea::vertical().max_height(190.0).show(ui, |ui| {
                if self.rows.is_empty() {
                    ui.label(RichText::new(strings::VOICES_EMPTY).color(ui.visuals().weak_text_color()));
                } else {
                    for row in &mut self.rows {
                        ui.horizontal(|ui| {
                            let enabled = matches!(row.state, VoiceState::Ready | VoiceState::AlreadyExists);
                            ui.add_enabled(enabled, egui::Checkbox::without_text(&mut row.selected));
                            let title = if row.id.is_empty() {
                                row.display_name.clone()
                            } else {
                                format!("{} ({})", row.display_name, row.id)
                            };
                            ui.label(title);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (badge, color) = match row.state {
                                    VoiceState::Ready => (strings::STATE_READY, Color32::from_rgb(40, 140, 60)),
                                    VoiceState::AlreadyExists => {
                                        (strings::STATE_EXISTS, ui.visuals().weak_text_color())
                                    }
                                    VoiceState::NotDownloaded => {
                                        (strings::STATE_NOT_DOWNLOADED, Color32::from_rgb(190, 120, 30))
                                    }
                                    VoiceState::Unreadable => {
                                        (strings::STATE_UNREADABLE, Color32::from_rgb(190, 60, 60))
                                    }
                                };
                                ui.label(RichText::new(badge).small().color(color));
                            });
                        });
                    }
                }
            });

            let effects_text = if self.effects_found.is_empty() {
                strings::EFFECTS_NONE.to_string()
            } else {
                format!("{}: {}", strings::EFFECTS_LABEL, self.effects_found.join(", "))
            };
            ui.label(RichText::new(effects_text).small().color(ui.visuals().weak_text_color()));

            for note in &self.notices {
                ui.label(RichText::new(note).small().color(Color32::from_rgb(170, 110, 30)));
            }

            ui.add_space(6.0);

            // 3. Target
            ui.separator();
            ui.strong(strings::SECTION_TARGET);
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.target_dir);
                if ui.button(strings::BTN_PICK_TARGET).clicked()
                    && let Some(dir) = rfd::FileDialog::new().set_title(strings::DIALOG_PICK_TARGET_TITLE).pick_folder()
                {
                    self.target_dir = dir.to_string_lossy().into_owned();
                    self.target_auto_detected = false;
                }
            });
            let hint = if self.target_auto_detected { strings::TARGET_AUTO_DETECTED } else { strings::TARGET_MANUAL };
            ui.label(RichText::new(hint).small().color(ui.visuals().weak_text_color()));
            ui.checkbox(&mut self.overwrite, strings::CHECK_OVERWRITE);

            ui.add_space(8.0);
            ui.separator();

            // 4. Action / Progress / Result
            match &self.phase {
                AppPhase::Idle | AppPhase::Cancelled => {
                    if matches!(self.phase, AppPhase::Cancelled) {
                        ui.label(RichText::new(strings::PROGRESS_CANCELLED).color(Color32::from_rgb(170, 110, 30)));
                    }
                    if ui.add_sized([ui.available_width(), 34.0], egui::Button::new(strings::BTN_EXTRACT)).clicked() {
                        self.start_extract();
                    }
                }
                AppPhase::Scanning => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(strings::PROGRESS_SCANNING);
                        if ui.button(strings::BTN_CANCEL).clicked()
                            && let Some(flag) = &self.cancel_flag
                        {
                            flag.store(true, Ordering::Relaxed);
                        }
                    });
                }
                AppPhase::Extracting { current, total, label } => {
                    let frac = if *total > 0 { *current as f32 / *total as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(frac).text(strings::progress_item(*current, *total, label)));
                    ui.horizontal(|ui| {
                        ui.label(strings::PROGRESS_EXTRACTING);
                        if ui.button(strings::BTN_CANCEL).clicked() {
                            if let Some(flag) = &self.cancel_flag {
                                flag.store(true, Ordering::Relaxed);
                            }
                            ui.label(strings::PROGRESS_CANCELLING);
                        }
                    });
                }
                AppPhase::Done(summary) => {
                    let target_open = summary.target_voices_dir.clone();
                    ui.label(RichText::new(strings::RESULT_TITLE_DONE).strong().color(Color32::from_rgb(40, 140, 60)));
                    ui.label(strings::result_summary(
                        summary.written_voices,
                        summary.overwritten_voices,
                        summary.skipped_voices,
                        summary.written_effects,
                    ));
                    ui.label(RichText::new(strings::result_folder(&target_open.to_string_lossy())).small());
                    ui.horizontal(|ui| {
                        if ui.button(strings::BTN_OPEN_FOLDER).clicked() {
                            open_folder(&target_open);
                        }
                        if ui.button(strings::BTN_EXTRACT).clicked() {
                            self.start_extract();
                        }
                    });
                }
                AppPhase::Error { title, detail } => {
                    ui.label(RichText::new(title).strong().color(Color32::from_rgb(190, 60, 60)));
                    ui.label(detail);
                }
            }
        });
    }
}

fn sample_voice_rows() -> Vec<VoiceRow> {
    vec![
        VoiceRow {
            id: "snd_default_woman_kor".into(),
            display_name: "기본음성 (여성, 국문)".into(),
            state: VoiceState::AlreadyExists,
            selected: false,
        },
        VoiceRow { id: "snd_yuna".into(), display_name: "유나".into(), state: VoiceState::Ready, selected: true },
        VoiceRow { id: "snd_chulsoo".into(), display_name: "철수".into(), state: VoiceState::Ready, selected: true },
        VoiceRow {
            id: "snd_default_man_kor".into(),
            display_name: "기본음성 (남성, 국문)".into(),
            state: VoiceState::NotDownloaded,
            selected: false,
        },
    ]
}

fn install_korean_font(ctx: &egui::Context) {
    #[cfg(windows)]
    let candidates = [r"C:\Windows\Fonts\malgun.ttf", r"C:\Windows\Fonts\malgunsl.ttf"];
    #[cfg(not(windows))]
    let candidates: [&str; 0] = [];

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.insert("malgun".to_string(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "malgun".to_string());
            ctx.set_fonts(fonts);
            break;
        }
    }
}

fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("스크린샷 폴더를 만들지 못했습니다: {e}"))?;
    }
    image::save_buffer(path, rgba, width, height, image::ColorType::Rgba8)
        .map_err(|e| format!("스크린샷 저장 실패: {e}"))
}

fn open_folder(path: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

/// Run a scan outside the UI thread; testable without opening a window.
pub fn run_scan_worker(source: ScanSource, adb_path: Option<&Path>, cancel: &AtomicBool) -> WorkerEvent {
    let mut input_paths = Vec::new();
    let mut notices = Vec::new();
    let mut unrooted_device = false;
    let mut _staging_guard = None;

    match source {
        ScanSource::Device { serial, state } => {
            if state == "unauthorized" {
                return WorkerEvent::Error {
                    title: strings::SOURCE_DEVICE_UNAUTHORIZED.into(),
                    detail: strings::ERROR_UNAUTHORIZED_DETAIL.into(),
                };
            }
            let Some(adb) = adb_path else {
                return WorkerEvent::Error {
                    title: strings::ERROR_TITLE.into(),
                    detail: strings::SOURCE_ADB_MISSING.into(),
                };
            };
            let staging = match tempfile::Builder::new().prefix("pqpnavi-gui-scan-").tempdir() {
                Ok(dir) => dir,
                Err(e) => {
                    return WorkerEvent::Error {
                        title: strings::ERROR_TITLE.into(),
                        detail: format!("임시 폴더를 만들지 못했습니다: {e}"),
                    };
                }
            };
            let addrs = if serial.contains(':') { vec![serial.clone()] } else { Vec::new() };
            match pull_from_device(adb, staging.path(), &addrs, Some(serial.as_str()), DeviceFilter::Any) {
                Ok(pulled) => {
                    input_paths.extend(pulled.apk_files);
                    input_paths.extend(pulled.extra_dlc_files);
                    notices = pulled.notices;
                    unrooted_device = !pulled.used_root;
                    _staging_guard = Some(staging);
                }
                Err(detail) => {
                    return WorkerEvent::Error {
                        title: strings::ERROR_TITLE.into(),
                        detail: format!("{detail}\n{}", strings::ERROR_NO_DEVICE_NEXT),
                    };
                }
            }
        }
        ScanSource::LocalPaths(paths) => {
            input_paths.extend(paths);
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return WorkerEvent::ScanCancelled;
    }

    let collected = collect_from_paths(&input_paths);
    if cancel.load(Ordering::Relaxed) {
        return WorkerEvent::ScanCancelled;
    }
    match collected {
        Ok(bundle) => WorkerEvent::ScanFinished { bundle, notices, unrooted_device },
        Err(detail) => WorkerEvent::Error { title: strings::ERROR_TITLE.into(), detail },
    }
}

/// Show the missing-adb notice only when no adb is found and no local file or device source is active.
pub fn should_show_adb_missing_notice(has_adb: bool, has_local_source: bool, has_device_source: bool) -> bool {
    !has_adb && !has_local_source && !has_device_source
}

/// Run the desktop GUI window.
pub fn run_gui(opts: GuiLaunchOptions) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([640.0, 560.0])
            .with_min_inner_size([520.0, 420.0])
            .with_title(strings::WINDOW_TITLE)
            .with_active(opts.screenshot_path.is_none()),
        ..Default::default()
    };
    eframe::run_native(strings::WINDOW_TITLE, options, Box::new(|cc| Ok(Box::new(VoiceExtractApp::new(cc, opts)))))
        .map_err(|e| format!("창을 열지 못했습니다: {e}"))
}
