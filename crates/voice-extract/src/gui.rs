//! Desktop window for extracting KakaoNavi voices: the one-button view and the manual view.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Frame, Margin, RichText};

use crate::adb::{
    DeviceFilter, discover_emulator_ports, discover_emulator_roots, find_adb, is_emulator_serial, probe_devices,
    pull_from_device,
};
use crate::archive::{ExtractedBundle, collect_from_paths};
use crate::auto::{AutoCallbacks, AutoError, AutoOptions, AutoSummary, run_auto};
use crate::output::detect_mod_dir;
use crate::style::{self, Kind, Sign};
use crate::{ExtractReport, strings, write_selected};

/// Pre-populated UI states used for verification screenshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoState {
    Found,
    Running,
    Done,
    Unauthorized,
    Idle,
    AutoRunning,
    Question,
    AutoDone,
    AutoError,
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
    AutoStatus(String),
    AutoQuestion { question: String, accept: &'static str },
    AutoFinished(Box<Result<AutoSummary, AutoError>>),
}

/// What the one-button view shows.
enum AutoPhase {
    Idle,
    Running { status: String },
    Question { question: String, accept: &'static str },
    Finished(Box<Result<AutoSummary, AutoError>>),
}

struct WindowCallbacks {
    events: Sender<WorkerEvent>,
    answers: Receiver<bool>,
}

impl WindowCallbacks {
    fn ask(&mut self, question: &str, accept: &'static str) -> bool {
        let _ = self.events.send(WorkerEvent::AutoQuestion { question: question.to_string(), accept });
        // A closed window drops the sender, which answers no.
        self.answers.recv().unwrap_or(false)
    }
}

impl AutoCallbacks for WindowCallbacks {
    fn on_status(&mut self, message: &str) {
        let _ = self.events.send(WorkerEvent::AutoStatus(message.to_string()));
    }

    fn confirm_start_mumu(&mut self, question: &str) -> bool {
        self.ask(question, strings::BTN_START_MUMU)
    }

    fn confirm_enable_root(&mut self, question: &str) -> bool {
        self.ask(question, strings::BTN_ALLOW_AND_CONTINUE)
    }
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
    auto: AutoPhase,
    advanced: bool,
    sources_loaded: bool,
    explicit_target: Option<PathBuf>,
    answer_tx: Option<Sender<bool>>,
    close_when_done: bool,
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
    /// How far the one-button run has come; it never goes back.
    auto_step: usize,
    /// The view the window frame was last set up for.
    shaped_advanced: Option<bool>,
    /// The content height and zoom the one-button window was last sized to.
    auto_height: Option<(f32, f32)>,
    /// Height of what stands below the voice list of the manual view.
    below_list: f32,
    /// Height of the status line and the buttons of the manual view.
    action_height: f32,
}

impl VoiceExtractApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: GuiLaunchOptions) -> Self {
        style::install(&cc.egui_ctx);

        let explicit_target = opts.initial_target.clone();
        let detected = opts.initial_target.or_else(|| detect_mod_dir(&opts.search_roots));
        let target_auto_detected = detected.is_some();
        let target_dir = detected
            .unwrap_or_else(|| opts.search_roots.first().cloned().unwrap_or_else(|| PathBuf::from(".")).join("PqpNavi"))
            .to_string_lossy()
            .into_owned();

        let mut app = Self {
            auto: AutoPhase::Idle,
            advanced: false,
            sources_loaded: false,
            explicit_target,
            answer_tx: None,
            close_when_done: false,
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
            auto_step: 0,
            shaped_advanced: None,
            auto_height: None,
            below_list: 120.0,
            action_height: 128.0,
        };

        if let Some(demo) = opts.demo_state {
            app.apply_demo_state(demo);
        } else if !opts.initial_inputs.is_empty() {
            for path in opts.initial_inputs {
                app.sources.push(SourceEntry::Local { path });
            }
            app.open_advanced();
        }

        app
    }

    /// The manual list looks for devices only when it is first opened.
    fn open_advanced(&mut self) {
        self.advanced = true;
        if !self.sources_loaded {
            self.sources_loaded = true;
            self.refresh_sources();
        }
    }

    fn auto_running(&self) -> bool {
        matches!(self.auto, AutoPhase::Running { .. } | AutoPhase::Question { .. })
    }

    fn start_auto(&mut self) {
        if self.worker_rx.is_some() {
            return;
        }
        let (events, rx) = mpsc::channel();
        let (answer_tx, answers) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let options = AutoOptions {
            search_roots: self.search_roots.clone(),
            explicit_output: self.explicit_target.clone(),
            ..AutoOptions::default()
        };
        self.worker_rx = Some(rx);
        self.cancel_flag = Some(cancel.clone());
        self.answer_tx = Some(answer_tx);
        self.auto_step = 0;
        self.set_auto_status(strings::AUTO_FINDING_EMULATOR.into());

        thread::spawn(move || {
            let mut callbacks = WindowCallbacks { events: events.clone(), answers };
            let result = run_auto(&options, &cancel, &mut callbacks);
            let _ = events.send(WorkerEvent::AutoFinished(Box::new(result)));
        });
    }

    fn answer(&mut self, yes: bool) {
        if let Some(tx) = &self.answer_tx {
            let _ = tx.send(yes);
        }
        self.set_auto_status(strings::AUTO_FINDING_EMULATOR.into());
    }

    fn cancel_auto(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        if matches!(self.auto, AutoPhase::Question { .. }) {
            self.answer(false);
        }
        self.set_auto_status(strings::PROGRESS_CANCELLING.into());
    }

    /// Closing the window in the middle of a run cancels it and waits for root to be switched off.
    fn handle_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.auto_running() && self.worker_rx.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_when_done = true;
            self.cancel_auto();
        }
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
                self.cancel_flag = Some(Arc::default());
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
            DemoState::Idle => {}
            DemoState::AutoRunning => self.set_auto_status(strings::AUTO_READING_VOICES.into()),
            DemoState::Question => {
                self.auto = AutoPhase::Question {
                    question: strings::AUTO_PROMPT_KERNELSU.into(),
                    accept: strings::BTN_ALLOW_AND_CONTINUE,
                };
            }
            DemoState::AutoDone => {
                self.auto = AutoPhase::Finished(Box::new(Ok(AutoSummary {
                    voices: 23,
                    named: 23,
                    written: 23,
                    effects: 3,
                    targets: vec![PathBuf::from(
                        r"C:\Program Files (x86)\Steam\steamapps\common\Grand Theft Auto IV\GTAIV\plugins\PqpNavi",
                    )],
                    notices: vec![strings::internal_pulled(23)],
                    ..AutoSummary::default()
                })));
            }
            DemoState::AutoError => {
                self.auto = AutoPhase::Finished(Box::new(Err(AutoError {
                    message: strings::AUTO_KAKAONAVI_MISSING.into(),
                    notices: Vec::new(),
                    restore_failed: Vec::new(),
                })));
            }
        }
        self.advanced =
            matches!(state, DemoState::Found | DemoState::Running | DemoState::Done | DemoState::Unauthorized);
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
                WorkerEvent::AutoStatus(status) => self.set_auto_status(status),
                WorkerEvent::AutoQuestion { question, accept } => {
                    // A cancel that came before the question was shown has answered it.
                    if self.cancel_flag.as_ref().is_some_and(|f| f.load(Ordering::Relaxed)) {
                        self.answer(false);
                    } else {
                        self.auto = AutoPhase::Question { question, accept };
                    }
                }
                WorkerEvent::AutoFinished(result) => {
                    let restored = match result.as_ref() {
                        Ok(summary) => summary.restore_failed.is_empty(),
                        Err(error) => error.restore_failed.is_empty(),
                    };
                    if std::mem::take(&mut self.close_when_done) && restored {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    self.auto = AutoPhase::Finished(result);
                    finished = true;
                }
            }
        }
        if disconnected && !finished {
            let stopped = "작업이 예기치 않게 종료되었습니다.";
            if self.auto_running() {
                self.auto = AutoPhase::Finished(Box::new(Err(AutoError {
                    message: stopped.into(),
                    notices: Vec::new(),
                    restore_failed: Vec::new(),
                })));
            } else if self.cancel_flag.as_ref().is_some_and(|f| f.load(Ordering::Relaxed)) {
                self.phase = AppPhase::Cancelled;
            } else {
                self.phase = AppPhase::Error { title: strings::ERROR_TITLE.into(), detail: stopped.into() };
            }
            finished = true;
        }
        if finished {
            self.worker_rx = None;
            self.cancel_flag = None;
            self.answer_tx = None;
        } else if self.worker_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() || self.auto_running() {
            return;
        }
        self.advanced = true;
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
        self.handle_close(&ctx);
        self.handle_screenshot(&ctx);
        self.shape_window(&ctx);

        if self.advanced {
            self.advanced_view(ui);
        } else {
            self.auto_view(ui);
        }
    }
}

/// Width of the one-button view; its height follows the content.
const AUTO_WIDTH: f32 = 520.0;
const ADVANCED_SIZE: egui::Vec2 = egui::vec2(660.0, 720.0);
const ADVANCED_MIN_SIZE: egui::Vec2 = egui::vec2(560.0, 420.0);
const MIN_LIST_HEIGHT: f32 = 130.0;
const MANUAL_TOP: i8 = 10;
/// Room for the text of every usual state, so that the button stays in place from one to the next.
const STATE_HEIGHT: f32 = 94.0;
/// The same for the status line of the manual view.
const STATUS_HEIGHT: f32 = 44.0;
const CANCEL_WIDTH: f32 = 96.0;
const AUTO_STEPS: usize = 4;

/// The step of the one-button flow a status belongs to, unless it says nothing about the way.
fn auto_step(status: &str) -> Option<usize> {
    match status {
        strings::AUTO_FINDING_EMULATOR | strings::AUTO_STARTING_EMULATOR => Some(0),
        strings::AUTO_RESTARTING_EMULATOR | strings::AUTO_ENABLING_ROOT => Some(1),
        strings::AUTO_WAITING_DOWNLOAD | strings::AUTO_READING_VOICES => Some(2),
        strings::AUTO_RESTORING_ROOT | strings::PROGRESS_CANCELLING => None,
        _ => Some(3),
    }
}

enum AutoAction {
    Start,
    Accept,
    Cancel,
    Open(PathBuf),
    Advanced,
}

enum ManualAction {
    Extract,
    Cancel,
    Open(PathBuf),
}

impl VoiceExtractApp {
    fn set_auto_status(&mut self, status: String) {
        self.auto_step = self.auto_step.max(auto_step(&status).unwrap_or(0));
        self.auto = AutoPhase::Running { status };
    }

    fn cancelling(&self) -> bool {
        self.cancel_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// The one-button view has the size of its content, the manual view can be resized for its list.
    fn shape_window(&mut self, ctx: &egui::Context) {
        if self.shaped_advanced == Some(self.advanced) {
            return;
        }
        self.shaped_advanced = Some(self.advanced);
        self.auto_height = None;
        if ctx.input(|i| i.viewport().maximized) == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        let min_size = if self.advanced { ADVANCED_MIN_SIZE } else { egui::Vec2::ZERO };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_size));
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(self.advanced));
        ctx.send_viewport_cmd(egui::ViewportCommand::EnableButtons {
            close: true,
            minimized: true,
            maximize: self.advanced,
        });
        if self.advanced {
            resize_window(ctx, ADVANCED_SIZE);
        }
    }

    fn auto_view(&mut self, ui: &mut egui::Ui) {
        let ground = style::ground(ui, Margin::ZERO);
        let content = egui::CentralPanel::default().frame(ground).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(24, 20)).show(ui, |ui| self.auto_content(ui)).inner
            })
        });
        let wanted = (content.inner.content_size.y.ceil(), ui.ctx().zoom_factor());
        if self.auto_height != Some(wanted) {
            self.auto_height = Some(wanted);
            resize_window(ui.ctx(), egui::vec2(AUTO_WIDTH, wanted.0));
        }

        match content.inner.inner {
            Some(AutoAction::Start) => self.start_auto(),
            Some(AutoAction::Accept) => self.answer(true),
            Some(AutoAction::Cancel) => self.cancel_auto(),
            Some(AutoAction::Open(folder)) => open_folder(&folder),
            Some(AutoAction::Advanced) => self.open_advanced(),
            None => {}
        }
    }

    fn auto_content(&self, ui: &mut egui::Ui) -> Option<AutoAction> {
        let mut action = None;
        style::card(ui).inner_margin(Margin::same(18)).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                style::sign(ui, self.auto_sign(), 48.0);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(STATE_HEIGHT);
                    self.auto_state(ui, &mut action);
                });
            });
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| self.auto_buttons(ui, &mut action));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let muted = style::palette(ui).muted;
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 150.0);
                style::small(ui, strings::SUBTITLE, muted);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let toggle = style::button(
                    ui,
                    !self.auto_running(),
                    Kind::Quiet,
                    strings::BTN_ADVANCED_TOGGLE,
                    egui::Vec2::ZERO,
                );
                if toggle.clicked() {
                    action = Some(AutoAction::Advanced);
                }
            });
        });
        action
    }

    fn auto_sign(&self) -> Sign {
        match &self.auto {
            AutoPhase::Idle => Sign::Bring,
            AutoPhase::Running { status } if status == strings::AUTO_WAITING_DOWNLOAD => Sign::Wait,
            AutoPhase::Running { .. } => Sign::Busy,
            AutoPhase::Question { .. } => Sign::Ask,
            AutoPhase::Finished(result) => match result.as_ref() {
                Ok(summary) if summary.cancelled => Sign::Stopped,
                Ok(summary) if summary.incomplete => Sign::Partial,
                Ok(_) => Sign::Done,
                Err(_) => Sign::Error,
            },
        }
    }

    fn auto_state(&self, ui: &mut egui::Ui, action: &mut Option<AutoAction>) {
        let p = style::palette(ui);
        let (notices, restore_failed) = match &self.auto {
            AutoPhase::Idle => {
                style::title(ui, strings::WINDOW_TITLE);
                ui.label(strings::AUTO_IDLE_HINT);
                return;
            }
            AutoPhase::Running { status } => {
                if status == strings::AUTO_WAITING_DOWNLOAD {
                    lead_and_rest(ui, status);
                } else if auto_step(status) == Some(AUTO_STEPS - 1) {
                    style::title(ui, strings::AUTO_WRITING);
                    style::path(ui, status, p.muted);
                } else {
                    style::title(ui, status);
                }
                return;
            }
            AutoPhase::Question { question, .. } => {
                lead_and_rest(ui, question);
                return;
            }
            AutoPhase::Finished(result) => match result.as_ref() {
                Ok(summary) if summary.cancelled => {
                    style::title(ui, strings::AUTO_CANCELLED);
                    (&summary.notices, &summary.restore_failed)
                }
                Ok(summary) => {
                    let title =
                        if summary.incomplete { strings::AUTO_INCOMPLETE_TITLE } else { strings::RESULT_TITLE_DONE };
                    style::title(ui, title);
                    ui.label(strings::auto_done_summary(
                        summary.written,
                        summary.overwritten,
                        summary.skipped,
                        summary.effects,
                        summary.targets.len(),
                    ));
                    if summary.named < summary.voices {
                        ui.label(strings::auto_voice_total(summary.voices, summary.named));
                    }
                    for target in &summary.targets {
                        let voices = target.join("voices");
                        let line = strings::result_folder(&voices.to_string_lossy());
                        if summary.targets.len() == 1 {
                            style::path(ui, &line, p.muted);
                            continue;
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width() - 100.0);
                                style::path(ui, &line, p.muted);
                            });
                            let size = egui::vec2(92.0, 0.0);
                            if style::button(ui, true, Kind::Plain, strings::BTN_OPEN_FOLDER, size).clicked() {
                                *action = Some(AutoAction::Open(voices));
                            }
                        });
                    }
                    (&summary.notices, &summary.restore_failed)
                }
                Err(error) => {
                    style::title(ui, strings::ERROR_TITLE);
                    ui.label(&error.message);
                    (&error.notices, &error.restore_failed)
                }
            },
        };
        for line in restore_failed {
            style::strong(ui, line, p.bad);
        }
        for line in notices {
            if !self.repeats_result(line) {
                style::small(ui, line, p.text);
            }
        }
    }

    /// The count of voices read from the app is already in the summary of a finished run.
    fn repeats_result(&self, note: &str) -> bool {
        matches!(&self.auto, AutoPhase::Finished(result)
            if result.as_ref().as_ref().is_ok_and(|s| (0..=s.voices).any(|n| note == strings::internal_pulled(n))))
    }

    fn auto_buttons(&self, ui: &mut egui::Ui, action: &mut Option<AutoAction>) {
        let full = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let main_beside = |other: f32| egui::vec2(full - other - gap, style::MAIN_HEIGHT);
        match &self.auto {
            AutoPhase::Running { .. } => {
                style::route(ui, main_beside(CANCEL_WIDTH), AUTO_STEPS, self.auto_step as f32, true);
                self.auto_cancel(ui, action);
            }
            AutoPhase::Question { accept, .. } => {
                if style::button(ui, true, Kind::Main, accept, main_beside(CANCEL_WIDTH)).clicked() {
                    *action = Some(AutoAction::Accept);
                }
                self.auto_cancel(ui, action);
            }
            AutoPhase::Idle | AutoPhase::Finished(_) => {
                let folder = match &self.auto {
                    AutoPhase::Finished(result) => match result.as_ref().as_ref().map(|s| s.targets.as_slice()) {
                        Ok([target]) => Some(target.join("voices")),
                        _ => None,
                    },
                    _ => None,
                };
                let enabled = self.worker_rx.is_none();
                let (kind, width) = if let Some(folder) = folder {
                    let again = 190.0;
                    if style::button(ui, true, Kind::Main, strings::BTN_OPEN_FOLDER, main_beside(again)).clicked() {
                        *action = Some(AutoAction::Open(folder));
                    }
                    (Kind::Plain, again)
                } else {
                    (Kind::Main, full)
                };
                let size = egui::vec2(width, style::MAIN_HEIGHT);
                if style::button(ui, enabled, kind, strings::BTN_AUTO_START, size).clicked() {
                    *action = Some(AutoAction::Start);
                }
            }
        }
    }

    fn auto_cancel(&self, ui: &mut egui::Ui, action: &mut Option<AutoAction>) {
        let size = egui::vec2(CANCEL_WIDTH, style::MAIN_HEIGHT);
        if style::button(ui, !self.cancelling(), Kind::Plain, strings::BTN_CANCEL, size).clicked() {
            *action = Some(AutoAction::Cancel);
        }
    }

    /// The action stays at the lower edge; on a small screen what stands above it scrolls.
    fn advanced_view(&mut self, ui: &mut egui::Ui) {
        let ground = style::ground(ui, Margin::ZERO);
        egui::CentralPanel::default().frame(ground).show(ui, |ui| {
            let whole = ui.max_rect();
            let split = whole.bottom() - self.action_height;
            let upper = egui::UiBuilder::new().max_rect(whole.with_max_y(split));
            ui.scope_builder(upper, |ui| {
                style::page(ui, |ui| {
                    let margin = Margin { left: 24, right: 24, top: MANUAL_TOP, bottom: 0 };
                    Frame::new().inner_margin(margin).show(ui, |ui| self.manual_choices(ui, split));
                });
            });
            let lower = egui::UiBuilder::new().max_rect(whole.with_min_y(split));
            let action = ui.scope_builder(lower, |ui| {
                let margin = Margin { left: 24, right: 24, top: 6, bottom: 20 };
                Frame::new().inner_margin(margin).show(ui, |ui| self.action_section(ui));
            });
            let height = action.response.rect.height();
            if (self.action_height - height).abs() > 0.5 {
                self.action_height = height;
                ui.ctx().request_discard("height of the action");
            }
        });
    }

    fn manual_choices(&mut self, ui: &mut egui::Ui, bottom: f32) {
        let start = ui.cursor().top();
        let visible = bottom - ui.clip_rect().top().max(0.0) - f32::from(MANUAL_TOP);
        let back =
            style::button(ui, self.worker_rx.is_none(), Kind::Quiet, strings::BTN_BACK_TO_AUTO, egui::Vec2::ZERO);
        if back.clicked() {
            self.advanced = false;
        }
        ui.add_space(2.0);
        self.source_section(ui);
        ui.add_space(10.0);
        let above = ui.cursor().top() - start;
        self.voice_section(ui, visible - above - self.below_list);

        // The voice list takes what stands above and below it leaves over.
        let top = ui.cursor().top();
        ui.add_space(10.0);
        self.target_section(ui);
        let below = ui.cursor().top() - top;
        if (self.below_list - below).abs() > 0.5 {
            self.below_list = below;
            ui.ctx().request_discard("height below the voice list");
        }
    }

    fn source_section(&mut self, ui: &mut egui::Ui) {
        let p = style::palette(ui);
        let busy = self.worker_rx.is_some();
        let buttons =
            [(true, strings::BTN_PICK_FILES), (true, strings::BTN_PICK_FOLDER), (!busy, strings::BTN_REFRESH)];
        match style::row(ui, &buttons, |ui| style::heading(ui, strings::SECTION_SOURCES)) {
            Some(0) => {
                if let Some(files) = rfd::FileDialog::new().set_title(strings::DIALOG_PICK_FILES_TITLE).pick_files()
                    && !files.is_empty()
                {
                    for f in &files {
                        if !self.sources.iter().any(|s| matches!(s, SourceEntry::Local { path } if path == f)) {
                            self.sources.push(SourceEntry::Local { path: f.clone() });
                        }
                    }
                    self.start_scan(ScanSource::LocalPaths(files));
                }
            }
            Some(1) => {
                if let Some(dir) = rfd::FileDialog::new().set_title(strings::DIALOG_PICK_FOLDER_TITLE).pick_folder() {
                    if !self.sources.iter().any(|s| matches!(s, SourceEntry::Local { path } if path == &dir)) {
                        self.sources.push(SourceEntry::Local { path: dir.clone() });
                    }
                    self.start_scan(ScanSource::LocalPaths(vec![dir]));
                }
            }
            Some(_) => self.refresh_sources(),
            None => {}
        }
        style::small(ui, strings::DROP_HINT, p.muted);

        let mut to_scan = None;
        let mut to_remove = None;
        style::list(ui, "sources", 104.0, true, |ui| {
            if self.sources.is_empty() {
                ui.label(RichText::new(strings::SOURCE_EMPTY).color(p.muted));
            }
            for (idx, src) in self.sources.iter().enumerate() {
                let buttons = [(!busy, strings::BTN_SCAN_SOURCE), (true, strings::BTN_REMOVE_SOURCE)];
                let shown = if matches!(src, SourceEntry::Local { .. }) { &buttons[..] } else { &buttons[..1] };
                let clicked = style::row(ui, shown, |ui| {
                    let is_unauth = matches!(src, SourceEntry::Device { state, .. } if state == "unauthorized");
                    let color = if is_unauth { p.warn } else { p.text };
                    style::one_line(ui, RichText::new(src.label()).color(color));
                });
                match clicked {
                    Some(0) => to_scan = Some(src.clone()),
                    Some(_) => to_remove = Some(idx),
                    None => {}
                }
            }
        });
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
        let has_local_source = self.sources.iter().any(|s| matches!(s, SourceEntry::Local { .. }));
        let has_device_source = self.sources.iter().any(|s| matches!(s, SourceEntry::Device { .. }));
        if should_show_adb_missing_notice(self.adb_path.is_some(), has_local_source, has_device_source) {
            style::small(ui, strings::SOURCE_ADB_MISSING, p.warn);
        }
    }

    /// `height` is the room for the heading and the list.
    fn voice_section(&mut self, ui: &mut egui::Ui, height: f32) {
        let start = ui.cursor().top();
        let p = style::palette(ui);
        let buttons = [(true, strings::BTN_SELECT_ALL), (true, strings::BTN_SELECT_NONE)];
        match style::row(ui, &buttons, |ui| style::heading(ui, strings::SECTION_VOICES)) {
            Some(0) => {
                for r in &mut self.rows {
                    if matches!(r.state, VoiceState::Ready | VoiceState::AlreadyExists) {
                        r.selected = true;
                    }
                }
            }
            Some(_) => {
                for r in &mut self.rows {
                    r.selected = false;
                }
            }
            None => {}
        }

        let heading = ui.cursor().top() - start;
        let height = (height - heading - ui.spacing().item_spacing.y).max(MIN_LIST_HEIGHT);
        style::list(ui, "voices", height, false, |ui| {
            // In the list, so that a long notice leaves with the first rows when it is scrolled.
            for note in &self.notices {
                style::small(ui, note, p.warn);
            }
            if self.rows.is_empty() {
                ui.label(RichText::new(strings::VOICES_EMPTY).color(p.muted));
                return;
            }
            let effects = if self.effects_found.is_empty() {
                strings::EFFECTS_NONE.to_string()
            } else {
                format!("{}: {}", strings::EFFECTS_LABEL, self.effects_found.join(", "))
            };
            style::small(ui, &effects, p.muted);
            for row in &mut self.rows {
                let y = ui.cursor().top() - ui.spacing().item_spacing.y / 2.0;
                ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, p.line));
                voice_row(ui, row);
            }
        });
    }

    fn target_section(&mut self, ui: &mut egui::Ui) {
        let p = style::palette(ui);
        style::heading(ui, strings::SECTION_TARGET);
        let pick = style::row(ui, &[(true, strings::BTN_PICK_TARGET)], |ui| {
            let field = egui::TextEdit::singleline(&mut self.target_dir);
            ui.add(field.desired_width(f32::INFINITY).margin(Margin::symmetric(10, 6)));
        });
        if pick.is_some()
            && let Some(dir) = rfd::FileDialog::new().set_title(strings::DIALOG_PICK_TARGET_TITLE).pick_folder()
        {
            self.target_dir = dir.to_string_lossy().into_owned();
            self.target_auto_detected = false;
        }
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                style::check(ui, true, &mut self.overwrite, strings::CHECK_OVERWRITE, "");
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let hint =
                        if self.target_auto_detected { strings::TARGET_AUTO_DETECTED } else { strings::TARGET_MANUAL };
                    style::one_line(ui, RichText::new(hint).small().color(p.muted));
                });
            });
        });
    }

    fn action_section(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        ui.horizontal_top(|ui| {
            ui.set_min_height(STATUS_HEIGHT);
            self.manual_state(ui);
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| self.manual_buttons(ui, &mut action));
        match action {
            Some(ManualAction::Extract) => self.start_extract(),
            Some(ManualAction::Cancel) => {
                if let Some(flag) = &self.cancel_flag {
                    flag.store(true, Ordering::Relaxed);
                }
            }
            Some(ManualAction::Open(folder)) => open_folder(&folder),
            None => {}
        }
    }

    fn manual_state(&self, ui: &mut egui::Ui) {
        let p = style::palette(ui);
        let mark = match &self.phase {
            AppPhase::Idle => {
                if !self.rows.is_empty() {
                    let ready = self.rows.iter().filter(|r| r.state == VoiceState::Ready).count();
                    let missing = self.rows.iter().filter(|r| r.state == VoiceState::NotDownloaded).count();
                    let selected = self.rows.iter().filter(|r| r.selected).count();
                    let summary = egui::Label::new(strings::selected_summary(selected, ready, missing));
                    ui.add_sized([ui.available_width(), STATUS_HEIGHT], summary);
                }
                return;
            }
            AppPhase::Scanning | AppPhase::Extracting { .. } => Sign::Busy,
            AppPhase::Cancelled => Sign::Stopped,
            AppPhase::Done(_) => Sign::Done,
            AppPhase::Error { .. } => Sign::Error,
        };
        style::sign(ui, mark, 40.0);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.spacing_mut().interact_size.y = 0.0;
            match &self.phase {
                AppPhase::Idle => {}
                AppPhase::Cancelled | AppPhase::Scanning => {
                    let status = match &self.phase {
                        AppPhase::Cancelled => strings::PROGRESS_CANCELLED,
                        _ if self.cancelling() => strings::PROGRESS_CANCELLING,
                        _ => strings::PROGRESS_SCANNING,
                    };
                    // A single line stands beside the middle of the sign.
                    ui.add_space(10.0);
                    style::strong(ui, status, p.text);
                }
                AppPhase::Extracting { current, total, label } => {
                    let status =
                        if self.cancelling() { strings::PROGRESS_CANCELLING } else { strings::PROGRESS_EXTRACTING };
                    style::strong(ui, status, p.text);
                    ui.horizontal(|ui| {
                        let travelled = if *total > 0 { *current as f32 / *total as f32 } else { 0.0 };
                        style::route(ui, egui::vec2(200.0, 18.0), 1, travelled, true);
                        let item = RichText::new(strings::progress_item(*current, *total, label)).small();
                        style::one_line(ui, item.color(p.muted));
                    });
                }
                AppPhase::Done(summary) => {
                    style::strong(ui, strings::RESULT_TITLE_DONE, p.good);
                    let result = strings::result_summary(
                        summary.written_voices,
                        summary.overwritten_voices,
                        summary.skipped_voices,
                        summary.written_effects,
                    );
                    style::small(ui, &result, p.text);
                }
                AppPhase::Error { title, detail } => {
                    style::strong(ui, title, p.bad);
                    egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| style::small(ui, detail, p.text));
                }
            }
        });
    }

    fn manual_buttons(&self, ui: &mut egui::Ui, action: &mut Option<ManualAction>) {
        let full = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let main_beside = |other: f32| egui::vec2(full - other - gap, style::MAIN_HEIGHT);
        match &self.phase {
            AppPhase::Scanning | AppPhase::Extracting { .. } => {
                style::button(ui, false, Kind::Main, strings::BTN_EXTRACT, main_beside(CANCEL_WIDTH));
                let stoppable = self.cancel_flag.is_some() && !self.cancelling();
                let size = egui::vec2(CANCEL_WIDTH, style::MAIN_HEIGHT);
                if style::button(ui, stoppable, Kind::Plain, strings::BTN_CANCEL, size).clicked() {
                    *action = Some(ManualAction::Cancel);
                }
            }
            AppPhase::Done(summary) => {
                let again = 190.0;
                if style::button(ui, true, Kind::Main, strings::BTN_OPEN_FOLDER, main_beside(again)).clicked() {
                    *action = Some(ManualAction::Open(summary.target_voices_dir.clone()));
                }
                let size = egui::vec2(again, style::MAIN_HEIGHT);
                if style::button(ui, true, Kind::Plain, strings::BTN_EXTRACT, size).clicked() {
                    *action = Some(ManualAction::Extract);
                }
            }
            AppPhase::Idle | AppPhase::Cancelled | AppPhase::Error { .. } => {
                let size = egui::vec2(full, style::MAIN_HEIGHT);
                if style::button(ui, true, Kind::Main, strings::BTN_EXTRACT, size).clicked() {
                    *action = Some(ManualAction::Extract);
                }
            }
        }
    }
}

/// The first sentence as the title, what follows below it.
fn lead_and_rest(ui: &mut egui::Ui, text: &str) {
    match text.split_once(". ") {
        Some((lead, rest)) => {
            style::title(ui, &format!("{lead}."));
            ui.label(rest);
        }
        None => style::title(ui, text),
    }
}

fn voice_row(ui: &mut egui::Ui, row: &mut VoiceRow) {
    let p = style::palette(ui);
    let (badge, color) = match row.state {
        VoiceState::Ready => (strings::STATE_READY, p.good),
        VoiceState::AlreadyExists => (strings::STATE_EXISTS, p.muted),
        VoiceState::NotDownloaded => (strings::STATE_NOT_DOWNLOADED, p.warn),
        VoiceState::Unreadable => (strings::STATE_UNREADABLE, p.bad),
    };
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            style::small(ui, badge, color);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if row.id.is_empty() {
                    style::one_line(ui, &row.display_name);
                } else {
                    let enabled = matches!(row.state, VoiceState::Ready | VoiceState::AlreadyExists);
                    style::check(ui, enabled, &mut row.selected, &row.display_name, &format!("({})", row.id));
                }
            });
        });
    });
}

/// Resize the window within its screen, moving it up when it would run off the lower edge.
fn resize_window(ctx: &egui::Context, size: egui::Vec2) {
    const TITLE_BAR: f32 = 32.0;
    const TASK_BAR: f32 = 48.0;
    let (monitor, outer) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect));
    let mut size = size;
    if let Some(monitor) = monitor {
        size = size.min(monitor - egui::vec2(0.0, TITLE_BAR + TASK_BAR));
        // The position counts from the main screen; a window above or below it is left where it is.
        if let Some(outer) = outer.filter(|outer| (0.0..monitor.y).contains(&outer.top())) {
            let over = outer.top() + TITLE_BAR + size.y + TASK_BAR - monitor.y;
            if over > 0.0 {
                let top = (outer.top() - over).max(0.0);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(outer.left(), top)));
            }
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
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
    let mut voice_names = std::collections::BTreeMap::new();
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
                    input_paths.extend(pulled.inputs());
                    voice_names = pulled.voice_names;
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
        Ok(mut bundle) => {
            bundle.names.extend(voice_names);
            WorkerEvent::ScanFinished { bundle, notices, unrooted_device }
        }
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
            .with_inner_size([AUTO_WIDTH, 287.0])
            .with_title(strings::WINDOW_TITLE)
            .with_icon(style::window_icon())
            .with_active(opts.screenshot_path.is_none()),
        ..Default::default()
    };
    eframe::run_native(strings::WINDOW_TITLE, options, Box::new(|cc| Ok(Box::new(VoiceExtractApp::new(cc, opts)))))
        .map_err(|e| format!("창을 열지 못했습니다: {e}"))
}
