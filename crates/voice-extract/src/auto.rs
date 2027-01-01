//! The one-button flow shared by the window and `--auto`: find the emulator, get root for as long
//! as the copy takes, read voices, names and effects, and write them into the mod folder.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::adb::{
    AdbServerGuard, DeviceFilter, DeviceInfo, RootMode, detect_existing_root, detect_root_manager, disconnect,
    discover_emulator_ports, discover_emulator_roots, find_adb, has_downloaded_dlc_files, is_boot_completed,
    is_emulator_serial, is_kakaonavi_installed, probe_devices, pull_from_device_cancellable, read_boot_id,
};
use crate::archive::{ExtractedBundle, collect_from_paths};
use crate::mumu::{
    AppStart, MUMU_ERR_MAINNX_CONNECT, RootElevationGuard, find_mumu_instance_for_serial, find_mumu_manager,
    mumu_control_with_code, mumu_get_root_permission, mumu_list_instances, mumu_set_root_permission,
    set_kernelsu_shell_permission,
};
use crate::output::detect_all_mod_dirs;
use crate::{strings, write_selected};

#[derive(Clone, Debug)]
pub struct AutoOptions {
    pub adb_override: Option<PathBuf>,
    /// adb `HOST:PORT` targets tried besides the discovered emulator ports.
    pub connect_addrs: Vec<String>,
    /// Folders where a mod install is also looked for.
    pub search_roots: Vec<PathBuf>,
    pub explicit_output: Option<PathBuf>,
    pub overwrite: bool,
    /// Where a failed screen walk leaves what it saw.
    pub log_dir: PathBuf,
    /// Emulator install folders; `None` looks for them on this PC.
    pub install_roots: Option<Vec<PathBuf>>,
    pub download_wait: Duration,
    pub boot_wait: Duration,
    pub poll: Duration,
}

impl Default for AutoOptions {
    fn default() -> Self {
        Self {
            adb_override: None,
            connect_addrs: Vec::new(),
            search_roots: Vec::new(),
            explicit_output: None,
            overwrite: false,
            log_dir: std::env::var_os("LOCALAPPDATA")
                .map_or_else(std::env::temp_dir, PathBuf::from)
                .join("PqpNavi")
                .join("logs"),
            install_roots: None,
            download_wait: Duration::from_secs(600),
            boot_wait: Duration::from_secs(120),
            poll: Duration::from_secs(3),
        }
    }
}

pub trait AutoCallbacks {
    fn on_status(&mut self, message: &str);
    /// Ask whether to start a stopped MuMu instance.
    fn confirm_start_mumu(&mut self, question: &str) -> bool;
    /// Ask whether to switch on what reading the downloaded voices needs.
    fn confirm_enable_root(&mut self, question: &str) -> bool;
}

#[derive(Debug, Default)]
pub struct AutoSummary {
    pub voices: usize,
    pub named: usize,
    pub written: usize,
    pub overwritten: usize,
    pub skipped: usize,
    pub effects: usize,
    pub targets: Vec<PathBuf>,
    pub notices: Vec<String>,
    pub cancelled: bool,
    /// Some or all of the voices downloaded in the app were not read.
    pub incomplete: bool,
    /// What the user has to switch off by hand.
    pub restore_failed: Vec<String>,
}

#[derive(Debug)]
pub struct AutoError {
    pub message: String,
    pub notices: Vec<String>,
    pub restore_failed: Vec<String>,
}

enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

fn failed(message: &str) -> Stop {
    Stop::Failed(message.to_string())
}

/// Run the whole flow. Whatever it switched on is switched off again before it returns.
pub fn run_auto(opts: &AutoOptions, cancel: &AtomicBool, cb: &mut dyn AutoCallbacks) -> Result<AutoSummary, AutoError> {
    cb.on_status(strings::AUTO_FINDING_EMULATOR);
    let Some(adb) = find_adb(opts.adb_override.as_deref()) else {
        return Err(AutoError {
            message: strings::SOURCE_ADB_MISSING.into(),
            notices: Vec::new(),
            restore_failed: Vec::new(),
        });
    };
    // Declared before the run so that the server outlives the restoring of root.
    let _server = AdbServerGuard::start(&adb);

    let roots = opts.install_roots.clone().unwrap_or_else(discover_emulator_roots);
    let mumu = find_mumu_manager(&roots);
    let mumu_addrs = mumu
        .as_deref()
        .and_then(|mgr| mumu_list_instances(mgr).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| i.adb_port)
        .map(|port| format!("127.0.0.1:{port}"));
    let mut connect_addrs: Vec<String> = Vec::new();
    // The order matters: a device listed under two serials keeps the earlier address.
    for addr in opts.connect_addrs.iter().cloned().chain(mumu_addrs).chain(discover_emulator_ports(&roots)) {
        if !connect_addrs.contains(&addr) {
            connect_addrs.push(addr);
        }
    }

    let mut run = Run {
        opts,
        cancel,
        cb,
        adb: &adb,
        mumu,
        connect_addrs,
        root: None,
        prompt_target_name: None,
        notices: Vec::new(),
        restore_failed: Vec::new(),
    };
    let outcome = run.extract();
    run.restore();
    let Run { notices, restore_failed, .. } = run;
    match outcome {
        Ok(summary) => Ok(AutoSummary { notices, restore_failed, ..summary }),
        Err(Stop::Failed(message)) if !cancel.load(Ordering::Relaxed) => {
            Err(AutoError { message, notices, restore_failed })
        }
        Err(_) => Ok(AutoSummary { cancelled: true, notices, restore_failed, ..AutoSummary::default() }),
    }
}

struct Run<'a> {
    opts: &'a AutoOptions,
    cancel: &'a AtomicBool,
    cb: &'a mut dyn AutoCallbacks,
    adb: &'a Path,
    mumu: Option<PathBuf>,
    connect_addrs: Vec<String>,
    root: Option<RootElevationGuard>,
    prompt_target_name: Option<String>,
    notices: Vec<String>,
    restore_failed: Vec<String>,
}

impl Run<'_> {
    fn extract(&mut self) -> Result<AutoSummary, Stop> {
        let serial = self.find_device()?;
        self.check_cancel()?;
        let mode = self.obtain_root(&serial)?;
        self.check_cancel()?;
        self.wait_for_download(&serial, mode)?;

        self.cb.on_status(strings::AUTO_READING_VOICES);
        let staging = tempfile::Builder::new()
            .prefix("pqpnavi-auto-")
            .tempdir()
            .map_err(|e| format!("임시 폴더를 만들지 못했습니다: {e}"))?;
        let pulled = pull_from_device_cancellable(
            self.adb,
            staging.path(),
            &self.connect_addrs,
            Some(&serial),
            DeviceFilter::Any,
            self.cancel,
        );
        // Root is kept no longer than the copy takes.
        self.restore();
        self.check_cancel()?;
        let pulled = pulled?;
        let incomplete = !pulled.used_root || pulled.failed_voices > 0;
        let inputs = pulled.inputs();
        self.notices.extend(pulled.notices);
        let mut bundle = collect_from_paths(&inputs)?;
        bundle.names.extend(pulled.voice_names);
        self.notices.extend(bundle.skipped.iter().cloned());
        if bundle.voices.is_empty() && bundle.effects.is_empty() {
            return Err(failed(strings::AUTO_NOTHING_FOUND));
        }
        self.write(&bundle).map(|summary| AutoSummary { incomplete, ..summary })
    }

    /// An emulator with KakaoNavi, else a rooted phone with it (or any phone when no MuMu is
    /// installed), else an emulator started for it.
    fn find_device(&mut self) -> Result<String, Stop> {
        let devices = probe_devices(self.adb, &self.connect_addrs)?;
        let ready: Vec<&str> = devices.iter().filter(|d| d.state == "device").map(|d| d.serial.as_str()).collect();
        let emulators: Vec<&str> = ready.iter().copied().filter(|s| is_emulator_serial(s)).collect();
        let phones: Vec<&str> = ready.iter().copied().filter(|s| !is_emulator_serial(s)).collect();

        let navi_emulators: Vec<&str> =
            emulators.iter().copied().filter(|s| is_kakaonavi_installed(self.adb, s)).collect();
        if !navi_emulators.is_empty() {
            if let Some(rooted) = navi_emulators.iter().find(|s| detect_existing_root(self.adb, s) != RootMode::None) {
                return Ok((*rooted).to_string());
            }
            let chosen = navi_emulators[0].to_string();
            if navi_emulators.len() > 1 {
                self.prompt_target_name = Some(self.emulator_label(&chosen));
            }
            return Ok(chosen);
        }

        let navi_phones: Vec<&str> = phones.iter().copied().filter(|s| is_kakaonavi_installed(self.adb, s)).collect();
        if !navi_phones.is_empty() {
            if let Some(rooted) = navi_phones.iter().find(|s| detect_existing_root(self.adb, s) != RootMode::None) {
                return Ok((*rooted).to_string());
            }
            if !self.has_mumu_instance() {
                return Ok(navi_phones[0].to_string());
            }
        }

        self.check_cancel()?;
        let emulator = match emulators.first() {
            Some(serial) => (*serial).to_string(),
            None => self.start_mumu(&devices)?,
        };
        if is_kakaonavi_installed(self.adb, &emulator) {
            return Ok(emulator);
        }
        match self.show_store(&emulator)? {
            Some(file) => Err(Stop::Failed(format!(
                "{}\n{}",
                strings::AUTO_KAKAONAVI_MISSING,
                strings::screen_evidence(&file.display().to_string())
            ))),
            None => Err(failed(strings::AUTO_KAKAONAVI_MISSING)),
        }
    }

    /// Open KakaoNavi's store page for the user; the trace file when it never came to the front.
    fn show_store(&self, serial: &str) -> Result<Option<PathBuf>, Stop> {
        let mut store = AppStart::kakaonavi_store();
        let deadline = Instant::now() + self.opts.boot_wait;
        while !store.ensure_front(self.adb, serial) {
            if store.unresolvable() || Instant::now() >= deadline {
                return Ok(store.save(self.adb, serial, &self.opts.log_dir, strings::AUTO_KAKAONAVI_MISSING));
            }
            self.pause()?;
        }
        Ok(None)
    }

    fn has_mumu_instance(&self) -> bool {
        self.mumu.as_deref().and_then(|mgr| mumu_list_instances(mgr).ok()).is_some_and(|list| !list.is_empty())
    }

    fn emulator_label(&self, serial: &str) -> String {
        if let Some(mgr) = self.mumu.as_deref()
            && let Ok(instances) = mumu_list_instances(mgr)
            && let Some(index) = find_mumu_instance_for_serial(&instances, serial)
            && let Some(inst) = instances.into_iter().find(|i| i.index == index)
            && !inst.name.trim().is_empty()
        {
            return inst.name;
        }
        serial.to_string()
    }

    fn start_mumu(&mut self, devices: &[DeviceInfo]) -> Result<String, Stop> {
        let unauthorized = devices.iter().any(|d| d.state == "unauthorized");
        let nothing = if unauthorized { strings::AUTO_UNAUTHORIZED } else { strings::AUTO_NO_MUMU_FOUND };
        let Some(mgr) = self.mumu.clone() else {
            return Err(failed(nothing));
        };
        let instances = mumu_list_instances(&mgr)?;
        let Some(instance) = instances.iter().find(|i| i.is_started).or_else(|| instances.first()) else {
            return Err(failed(nothing));
        };
        if !instance.is_started {
            if !self.cb.confirm_start_mumu(&strings::confirm_start_mumu(&instance.name)) {
                return Err(Stop::Cancelled);
            }
            self.check_cancel()?;
            self.cb.on_status(strings::AUTO_STARTING_EMULATOR);
            self.control_with_retry(&mgr, instance.index, "launch")?;
        }
        self.wait_for_boot(&mgr, instance.index, None)
    }

    /// Run `MuMuManager control`, retrying only `-503` (mainnx not yet ready) within `boot_wait`.
    fn control_with_retry(&self, mgr: &Path, index: u32, action: &str) -> Result<(), Stop> {
        let deadline = Instant::now() + self.opts.boot_wait;
        loop {
            self.check_cancel()?;
            match mumu_control_with_code(mgr, index, action) {
                Ok(()) => return Ok(()),
                Err((Some(MUMU_ERR_MAINNX_CONNECT), msg)) => {
                    if Instant::now() >= deadline {
                        return Err(Stop::Failed(msg));
                    }
                    self.pause()?;
                }
                Err((_, msg)) => return Err(Stop::Failed(msg)),
            }
        }
    }

    /// Wait until the MuMu instance has booted, and after a restart until its boot id is a new one.
    fn wait_for_boot(&mut self, mgr: &Path, index: u32, old_boot: Option<&str>) -> Result<String, Stop> {
        let deadline = Instant::now() + self.opts.boot_wait;
        loop {
            self.check_cancel()?;
            // MuMu reports the port only once Android is starting.
            let port = mumu_list_instances(mgr)
                .ok()
                .and_then(|list| list.into_iter().find(|i| i.index == index))
                .and_then(|i| i.adb_port);
            if let Some(port) = port {
                let addr = format!("127.0.0.1:{port}");
                if !self.connect_addrs.contains(&addr) {
                    self.connect_addrs.insert(0, addr.clone());
                }
                let devices = probe_devices(self.adb, &self.connect_addrs).unwrap_or_default();
                match devices.iter().find(|d| d.serial == addr).map(|d| d.state.as_str()) {
                    Some("device")
                        if is_boot_completed(self.adb, &addr)
                            && old_boot
                                .is_none_or(|old| read_boot_id(self.adb, &addr).is_some_and(|new| new != old)) =>
                    {
                        return Ok(addr);
                    }
                    Some("offline") => disconnect(self.adb, &addr),
                    _ => {}
                }
            }
            if Instant::now() >= deadline {
                return Err(failed(strings::AUTO_BOOT_TIMEOUT));
            }
            self.pause()?;
        }
    }

    /// Root that is already there is used and left as it is. Otherwise, after one question, what an
    /// emulator needs is switched on and recorded so that `restore` switches it off again.
    fn obtain_root(&mut self, serial: &str) -> Result<RootMode, Stop> {
        let mut mode = detect_existing_root(self.adb, serial);
        if mode != RootMode::None || !is_emulator_serial(serial) {
            return Ok(mode);
        }
        let kernelsu = detect_root_manager(self.adb, serial) == Some("KernelSU");
        let mumu_off = self.mumu.clone().and_then(|mgr| {
            let index = find_mumu_instance_for_serial(&mumu_list_instances(&mgr).ok()?, serial)?;
            (mumu_get_root_permission(&mgr, index) == Ok(false)).then_some((mgr, index))
        });
        let base_question = match (&mumu_off, kernelsu) {
            (Some(_), true) => strings::AUTO_PROMPT_MUMU_AND_KERNELSU,
            (Some(_), false) => strings::AUTO_PROMPT_MUMU_ONLY,
            (None, true) => strings::AUTO_PROMPT_KERNELSU,
            // An unknown root manager or emulator: the copy itself says what the user can do.
            (None, false) => return Ok(mode),
        };
        let question = match &self.prompt_target_name {
            Some(name) => format!("{base_question}\n{}", strings::auto_prompt_target(name)),
            None => base_question.to_string(),
        };
        if !self.cb.confirm_enable_root(&question) {
            return Err(Stop::Cancelled);
        }
        self.check_cancel()?;
        let mut guard = RootElevationGuard::new(self.adb.to_path_buf(), serial.to_string(), self.opts.log_dir.clone());
        if let Some((mgr, index)) = mumu_off {
            guard.enabled_mumu_root = Some((mgr.clone(), index));
            self.root = Some(guard);
            self.cb.on_status(strings::AUTO_RESTARTING_EMULATOR);
            let old_boot = read_boot_id(self.adb, serial);
            mumu_set_root_permission(&mgr, index, true)?;
            self.control_with_retry(&mgr, index, "restart")?;
            self.wait_for_boot(&mgr, index, old_boot.as_deref())?;
            mode = detect_existing_root(self.adb, serial);
        } else {
            self.root = Some(guard);
        }
        if mode == RootMode::None && kernelsu {
            self.cb.on_status(strings::AUTO_ENABLING_ROOT);
            let mut tapped = false;
            let log_dir = &self.opts.log_dir;
            let res = set_kernelsu_shell_permission(self.adb, serial, true, self.cancel, &mut tapped, log_dir);
            if tapped && let Some(guard) = self.root.as_mut() {
                guard.enabled_kernelsu_shell = true;
            }
            res?;
            mode = detect_existing_root(self.adb, serial);
        }
        if mode == RootMode::None {
            self.notices.push(strings::AUTO_ROOT_STILL_OFF.into());
        }
        Ok(mode)
    }

    fn wait_for_download(&mut self, serial: &str, mode: RootMode) -> Result<(), Stop> {
        if mode == RootMode::None || !is_emulator_serial(serial) || has_downloaded_dlc_files(self.adb, serial, mode) {
            return Ok(());
        }
        let mut app = AppStart::kakaonavi();
        app.ensure_front(self.adb, serial);
        self.cb.on_status(strings::AUTO_WAITING_DOWNLOAD);
        let deadline = Instant::now() + self.opts.download_wait;
        while Instant::now() < deadline {
            self.pause()?;
            if has_downloaded_dlc_files(self.adb, serial, mode) {
                return Ok(());
            }
            app.ensure_front(self.adb, serial);
        }
        self.notices.push(strings::AUTO_NO_DOWNLOAD.into());
        if let Some(file) = app.save(self.adb, serial, &self.opts.log_dir, strings::AUTO_NO_DOWNLOAD) {
            self.notices.push(strings::screen_evidence(&file.display().to_string()));
        }
        Ok(())
    }

    fn write(&mut self, bundle: &ExtractedBundle) -> Result<AutoSummary, Stop> {
        let targets = match &self.opts.explicit_output {
            Some(dir) => vec![dir.clone()],
            None => {
                let mut found = detect_all_mod_dirs(&self.opts.search_roots);
                if found.is_empty() {
                    found.push(beside_program());
                }
                found
            }
        };
        let ids: Vec<String> = bundle.voices.keys().cloned().collect();
        let mut written = BTreeSet::new();
        let mut overwritten = BTreeSet::new();
        let mut effects = BTreeSet::new();
        let mut errors = Vec::new();
        let cancel = self.cancel;
        for target in &targets {
            self.cb.on_status(&strings::auto_writing_to(&target.display().to_string()));
            let mut proceed = |_: usize, _: usize, _: &str| !cancel.load(Ordering::Relaxed);
            match write_selected(bundle, &ids, target, self.opts.overwrite, &mut proceed) {
                Ok(report) => {
                    written.extend(report.written_voices);
                    overwritten.extend(report.overwritten_voices);
                    effects.extend(report.written_effects);
                    effects.extend(report.overwritten_effects);
                }
                Err(e) => errors.push(e),
            }
            self.check_cancel()?;
        }
        if !errors.is_empty() {
            return Err(Stop::Failed(errors.join("\n")));
        }
        Ok(AutoSummary {
            voices: ids.len(),
            named: ids.iter().filter(|id| bundle.names.contains_key(*id)).count(),
            written: written.len(),
            overwritten: overwritten.difference(&written).count(),
            skipped: ids.iter().filter(|id| !written.contains(*id) && !overwritten.contains(*id)).count(),
            effects: effects.len(),
            targets,
            ..AutoSummary::default()
        })
    }

    fn restore(&mut self) {
        if let Some(guard) = self.root.as_mut()
            && guard.has_changes()
        {
            self.cb.on_status(strings::AUTO_RESTORING_ROOT);
            let report = guard.restore();
            self.notices.extend(report.notes);
            self.restore_failed.extend(report.failures);
        }
    }

    fn check_cancel(&self) -> Result<(), Stop> {
        if self.cancel.load(Ordering::Relaxed) { Err(Stop::Cancelled) } else { Ok(()) }
    }

    /// Wait one poll interval, noticing a cancel within it.
    fn pause(&self) -> Result<(), Stop> {
        let end = Instant::now() + self.opts.poll;
        loop {
            self.check_cancel()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(100)));
        }
    }
}

/// The folder used when no installed mod is found.
fn beside_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("PqpNavi")
}
