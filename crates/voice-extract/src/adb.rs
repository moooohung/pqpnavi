//! USB phone and PC Android emulator `adb` integration for collecting the user's own
//! KakaoNavi downloaded voices (`.dlc`) and installed APK files.
//!
//! Never roots, patches, exploits, or starts an emulator. Internal storage is only read
//! when the device or emulator already has root enabled by its owner.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Default local TCP address used by the Android adb server.
pub const DEFAULT_ADB_SERVER_ADDR: &str = "127.0.0.1:5037";

/// MuMuPlayer base adb port for instance 0 (`16384 + 32 * n`).
pub const MUMU_BASE_ADB_PORT: u16 = 16384;
pub const MUMU_PORT_STEP: u16 = 32;

/// Known emulator process names (without `.exe`).
const EMULATOR_PROCESS_NAMES: &[&str] = &[
    "MuMuPlayer",
    "MuMuNxMain",
    "MuMuNxDevice",
    "MuMuVMMHeadless",
    "NemuPlayer",
    "dnplayer",
    "LDPlayer",
    "HD-Player",
    "Nox",
    "MEmu",
];

/// Known emulator keywords matched against Windows uninstall registry entries.
const EMULATOR_REGISTRY_KEYWORDS: &[&str] = &["mumu", "ldplayer", "bluestacks", "nox", "memu"];

fn new_cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub const KAKAONAVI_PACKAGE: &str = "com.locnall.KimGiSa";

/// Known root managers that hide `su` from `com.android.shell` until allowed by the owner.
const ROOT_MANAGERS: &[(&str, &str)] = &[("me.weishu.kernelsu", "KernelSU"), ("com.topjohnwu.magisk", "Magisk")];

const TCP_CONNECT_TIMEOUT: Duration = Duration::from_millis(150);

/// App-private internal storage directories confirmed from the decompiled app
/// (`getFilesDir() + "/KakaoNavi/KakaoNaviSDK/DlContent/"`).
pub const INTERNAL_DLC_DIRS: &[&str] = &[
    "/data/user/0/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent",
    "/data/data/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent",
];

/// External app directories that Android/adb may allow reading without root.
pub const EXTERNAL_DLC_DIRS: &[&str] = &[
    "/sdcard/Android/data/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent",
    "/sdcard/Android/data/com.locnall.KimGiSa/files/KNSDK",
];

/// App WebView HTTP cache directory where KakaoNavi stores the voice list JSON.
pub const INTERNAL_CACHE_DIR: &str = "/data/user/0/com.locnall.KimGiSa/cache/WebView/Default/HTTP Cache/Cache_Data";

/// Default local adb ports used by common Windows Android emulators.
pub const EMULATOR_ADB_PORTS: &[&str] = &[
    "127.0.0.1:7555",  // MuMuPlayer
    "127.0.0.1:16384", // MuMuPlayer 12
    "127.0.0.1:5555",  // Standard / BlueStacks / LDPlayer
    "127.0.0.1:62001", // Nox
    "127.0.0.1:21503", // MEmu
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootMode {
    None,
    Direct,
    Su,
}

/// Locate `adb` from: explicit path -> running server's `adb.exe` (when port 5037 is active) ->
/// `PATH` -> running emulator process folders -> uninstall registry `InstallLocation` ->
/// Android SDK & fixed fallback list.
pub fn find_adb(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return p.is_file().then(|| p.to_path_buf());
    }
    #[cfg(windows)]
    if is_adb_server_running()
        && let Some(running) = running_adb_exe_path()
    {
        return Some(running);
    }
    let exe_name = if cfg!(windows) { "adb.exe" } else { "adb" };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    #[cfg(windows)]
    {
        let running_roots = running_emulator_install_roots();
        if let Some(found) = find_adb_in_install_roots(&running_roots) {
            return Some(found);
        }
        let reg_roots = registry_emulator_install_roots();
        if let Some(found) = find_adb_in_install_roots(&reg_roots) {
            return Some(found);
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let cand = PathBuf::from(local).join("Android").join("Sdk").join("platform-tools").join("adb.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
        for root in fixed_emulator_roots() {
            if let Some(found) = find_adb_in_install_roots(std::slice::from_ref(&root)) {
                return Some(found);
            }
        }
        for cand in [r"C:\platform-tools\adb.exe", r"C:\Android\platform-tools\adb.exe"] {
            let path = PathBuf::from(cand);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Search emulator install roots (including `nx_main`, `nx_device/<ver>/shell`, and `shell`).
pub fn find_adb_in_install_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    for root in roots {
        for dir in candidate_root_ancestors(root) {
            for rel in ["adb.exe", "HD-Adb.exe", "nox_adb.exe", "shell/adb.exe", "nx_main/adb.exe"] {
                let cand = dir.join(rel);
                if cand.is_file() {
                    return Some(cand);
                }
            }
            let nx_device = dir.join("nx_device");
            if let Ok(entries) = std::fs::read_dir(&nx_device) {
                let mut versions: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
                versions.sort_by(|a, b| b.cmp(a));
                for ver_dir in versions {
                    let cand = ver_dir.join("shell").join("adb.exe");
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
    }
    None
}

fn candidate_root_ancestors(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = Some(path.to_path_buf());
    for _ in 0..4 {
        let Some(p) = cur else { break };
        if p.is_dir() && !out.contains(&p) {
            out.push(p.clone());
        }
        cur = p.parent().map(Path::to_path_buf);
    }
    out
}

/// Discover local emulator adb `HOST:PORT` targets from installed emulator folders,
/// falling back to `EMULATOR_ADB_PORTS`.
pub fn discover_emulator_ports(install_roots: &[PathBuf]) -> Vec<String> {
    let mut ports = Vec::new();
    let mut push_unique = |addr: String| {
        if !ports.iter().any(|p| p == &addr) {
            ports.push(addr);
        }
    };

    for root in install_roots {
        for dir in candidate_root_ancestors(root) {
            let vms_dir = dir.join("vms");
            let Ok(entries) = std::fs::read_dir(&vms_dir) else {
                continue;
            };
            let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
            dirs.sort();
            for vm_dir in dirs {
                let vm_cfg = vm_dir.join("configs").join("vm_config.json");
                if let Ok(text) = std::fs::read_to_string(&vm_cfg)
                    && let Some(port) = parse_mumu_adb_host_port(&text)
                {
                    push_unique(format!("127.0.0.1:{port}"));
                    continue;
                }
                if let Some(name) = vm_dir.file_name().and_then(|n| n.to_str())
                    && let Some(port) = mumu_port_from_instance_name(name)
                {
                    push_unique(format!("127.0.0.1:{port}"));
                }
            }
        }
    }

    for fallback in EMULATOR_ADB_PORTS {
        push_unique((*fallback).to_string());
    }
    ports
}

/// Collect all discoverable emulator install roots (running processes, registry, fixed fallbacks).
pub fn discover_emulator_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        for p in running_emulator_install_roots()
            .into_iter()
            .chain(registry_emulator_install_roots())
            .chain(fixed_emulator_roots())
        {
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
    }
    roots
}

/// Extract `nat.port_forward.adb.host_port` from MuMu `vm_config.json` text.
pub fn parse_mumu_adb_host_port(json_text: &str) -> Option<u16> {
    let adb_idx = json_text.find("\"adb\"")?;
    let rest = &json_text[adb_idx..];
    let brace_start = rest.find('{')?;
    let brace_end = rest[brace_start..].find('}')?;
    let block = &rest[brace_start..brace_start + brace_end];
    let key_idx = block.find("\"host_port\"")?;
    let after_key = &block[key_idx + "\"host_port\"".len()..];
    let colon_idx = after_key.find(':')?;
    let val = after_key[colon_idx + 1..].trim_start();
    let digits: String = if let Some(quoted) = val.strip_prefix('"') {
        quoted.chars().take_while(|c| c.is_ascii_digit()).collect()
    } else {
        val.chars().take_while(|c| c.is_ascii_digit()).collect()
    };
    digits.parse::<u16>().ok().filter(|&p| p > 0)
}

/// Compute `16384 + 32 * n` from a MuMu instance folder name like `MuMuPlayerGlobal-15.0-2`.
pub fn mumu_port_from_instance_name(name: &str) -> Option<u16> {
    if !name.to_ascii_lowercase().contains("mumu") {
        return None;
    }
    let suffix = name.rsplit('-').next()?;
    let idx: u16 = suffix.parse().ok()?;
    MUMU_BASE_ADB_PORT.checked_add(idx.checked_mul(MUMU_PORT_STEP)?)
}

#[cfg(windows)]
fn fixed_emulator_roots() -> Vec<PathBuf> {
    [
        r"C:\Program Files\Netease\MuMuPlayer",
        r"C:\Program Files\Netease\MuMuPlayer-12.0",
        r"C:\Program Files\Netease\MuMuPlayerGlobal-12.0",
        r"C:\LDPlayer\LDPlayer9",
        r"C:\LDPlayer\LDPlayer4.0",
        r"C:\Program Files\BlueStacks_nxt",
        r"C:\Program Files (x86)\Nox\bin",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect()
}

#[cfg(windows)]
fn refresh_processes_with_exe() -> Option<sysinfo::System> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    Some(sys)
}

/// Find the executable path of a currently running `adb.exe` process (works from 32-bit WoW64).
#[cfg(windows)]
pub fn running_adb_exe_path() -> Option<PathBuf> {
    let sys = refresh_processes_with_exe()?;
    for process in sys.processes().values() {
        let name = process.name().to_string_lossy();
        if name.eq_ignore_ascii_case("adb.exe")
            && let Some(exe) = process.exe()
            && exe.is_file()
        {
            return Some(exe.to_path_buf());
        }
    }
    None
}

#[cfg(windows)]
fn running_emulator_install_roots() -> Vec<PathBuf> {
    let Some(sys) = refresh_processes_with_exe() else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for process in sys.processes().values() {
        let name = process.name().to_string_lossy();
        let stem = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(&name);
        if !EMULATOR_PROCESS_NAMES.iter().any(|n| n.eq_ignore_ascii_case(stem)) {
            continue;
        }
        if let Some(exe) = process.exe()
            && let Some(parent) = exe.parent()
        {
            let dir = parent.to_path_buf();
            if !roots.contains(&dir) {
                roots.push(dir);
            }
        }
    }
    roots
}

#[cfg(windows)]
fn registry_emulator_install_roots() -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

    const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut roots = Vec::new();

    let scan_root = |parent: &RegKey, out: &mut Vec<PathBuf>| {
        for name in parent.enum_keys().filter_map(Result::ok) {
            let Ok(sub) = parent.open_subkey_with_flags(&name, KEY_READ) else {
                continue;
            };
            let key_matches = EMULATOR_REGISTRY_KEYWORDS.iter().any(|k| name.to_ascii_lowercase().contains(k));
            let display_name: String = sub.get_value("DisplayName").unwrap_or_default();
            let name_matches = EMULATOR_REGISTRY_KEYWORDS.iter().any(|k| display_name.to_ascii_lowercase().contains(k));
            if !(key_matches || name_matches) {
                continue;
            }
            let Ok(loc) = sub.get_value::<String, _>("InstallLocation") else {
                continue;
            };
            let cleaned = loc.trim().trim_matches('"');
            if !cleaned.is_empty() {
                let path = PathBuf::from(cleaned);
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    };

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for flags in [KEY_READ | KEY_WOW64_64KEY, KEY_READ | KEY_WOW64_32KEY] {
        if let Ok(uninstall) = hklm.open_subkey_with_flags(UNINSTALL_KEY, flags) {
            scan_root(&uninstall, &mut roots);
        }
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(uninstall) = hkcu.open_subkey_with_flags(UNINSTALL_KEY, KEY_READ) {
        scan_root(&uninstall, &mut roots);
    }
    roots
}

fn is_tcp_port_open(addr: &str, timeout: Duration) -> bool {
    let Ok(sock) = addr.parse::<SocketAddr>() else {
        return true;
    };
    TcpStream::connect_timeout(&sock, timeout).is_ok()
}

fn connect_open_addrs(adb: &Path, connect_addrs: &[String]) {
    for addr in connect_addrs {
        if is_tcp_port_open(addr, TCP_CONNECT_TIMEOUT) {
            let _ = new_cmd(adb).args(["connect", addr]).output();
        }
    }
}

/// Safe TCP check that does NOT start or stop an adb server.
pub fn is_adb_server_running() -> bool {
    is_tcp_port_open(DEFAULT_ADB_SERVER_ADDR, TCP_CONNECT_TIMEOUT)
}

/// Stops an adb server on drop ONLY if this tool started it (i.e. it was not running beforehand).
pub struct AdbServerGuard<'a> {
    adb: &'a Path,
    server_was_running: bool,
    invoked: bool,
}

impl<'a> AdbServerGuard<'a> {
    /// Create a guard using a live TCP check on `127.0.0.1:5037`.
    pub fn acquire(adb: &'a Path) -> Self {
        Self::new_with_state(adb, is_adb_server_running())
    }

    /// Start the server now when none runs, so that guards taken by later calls leave it alone and
    /// this one stops it at the end. Its pipes are closed: a server holding them would hang the caller.
    pub fn start(adb: &'a Path) -> Self {
        let mut guard = Self::acquire(adb);
        if !guard.server_was_running {
            let _ = new_cmd(adb)
                .arg("start-server")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            guard.invoked = true;
        }
        guard
    }

    /// Create a guard with an explicit pre-existing server state (useful for tests).
    pub fn new_with_state(adb: &'a Path, server_was_running: bool) -> Self {
        Self { adb, server_was_running, invoked: false }
    }

    /// Record that an adb command that may launch the server was executed.
    pub fn mark_invoked(&mut self) {
        self.invoked = true;
    }

    /// Returns whether dropping this guard will invoke `adb kill-server`.
    pub fn will_kill_on_drop(&self) -> bool {
        !self.server_was_running && self.invoked
    }
}

impl Drop for AdbServerGuard<'_> {
    fn drop(&mut self) {
        if self.will_kill_on_drop() {
            let _ = new_cmd(self.adb).arg("kill-server").output();
        }
    }
}

/// Parse output of `adb devices`.
pub fn parse_adb_devices(output: &str) -> Vec<DeviceInfo> {
    let mut devices = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("List of devices") || line.starts_with('*') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(serial), Some(state)) = (parts.next(), parts.next()) {
            devices.push(DeviceInfo { serial: serial.to_string(), state: state.to_string() });
        }
    }
    devices
}

/// Parse output of `adb shell pm path <package>`.
pub fn parse_pm_paths(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed.strip_prefix("package:").map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
        })
        .collect()
}

/// Returns true for downloaded voice `.dlc` filenames (skipping `_info.dlc` and `_temp.dlc`).
pub fn is_complete_dlc_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dlc") && !lower.ends_with("_info.dlc") && !lower.ends_with("_temp.dlc")
}

/// Returns true for an emulator on this PC (`127.0.0.1:port`, `localhost:port` or `emulator-NNNN`).
/// Any other `host:port` is a phone connected over Wi-Fi.
pub fn is_emulator_serial(serial: &str) -> bool {
    ["127.0.0.1:", "localhost:", "emulator-"].iter().any(|prefix| serial.starts_with(prefix))
}

/// Filter applied when automatically choosing among connected ready devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFilter {
    Any,
    PhoneOnly,
    EmulatorOnly,
}

pub struct AdbPullResult {
    pub serial: String,
    pub apk_files: Vec<PathBuf>,
    pub extra_dlc_files: Vec<PathBuf>,
    pub voice_names: BTreeMap<String, String>,
    pub notices: Vec<String>,
    pub used_root: bool,
    /// Downloaded voices that could not be read whole and were left out.
    pub failed_voices: usize,
    pub root_manager: Option<&'static str>,
}

/// List currently connected adb devices without pulling files.
/// Deduplicates ready serials that share the same `boot_id`.
pub fn probe_devices(adb: &Path, connect_addrs: &[String]) -> Result<Vec<DeviceInfo>, String> {
    let mut guard = AdbServerGuard::acquire(adb);
    guard.mark_invoked();
    connect_open_addrs(adb, connect_addrs);
    let out = run_adb(adb, &["devices"])?;
    Ok(deduplicate_devices(adb, parse_adb_devices(&out), connect_addrs))
}

impl AdbPullResult {
    /// The files to read. Downloaded voices come first: for one id the first file wins, and the app
    /// may have downloaded a newer copy of the voice its APK ships.
    pub fn inputs(&self) -> Vec<PathBuf> {
        self.extra_dlc_files.iter().chain(&self.apk_files).cloned().collect()
    }
}

/// Pull downloaded `.dlc` files (external, and internal if root is already enabled)
/// plus the installed app's own APK files into `staging_dir`.
///
/// When `target_serial` is `Some`, that exact ready device is used.
/// When `None` and multiple ready devices exist, the first device matching `filter`
/// with KakaoNavi installed is chosen.
pub fn pull_from_device(
    adb: &Path,
    staging_dir: &Path,
    connect_addrs: &[String],
    target_serial: Option<&str>,
    filter: DeviceFilter,
) -> Result<AdbPullResult, String> {
    pull_from_device_cancellable(adb, staging_dir, connect_addrs, target_serial, filter, &AtomicBool::new(false))
}

/// [`pull_from_device`] that stops between files once `cancel` is set, returning what it has.
pub fn pull_from_device_cancellable(
    adb: &Path,
    staging_dir: &Path,
    connect_addrs: &[String],
    target_serial: Option<&str>,
    filter: DeviceFilter,
    cancel: &AtomicBool,
) -> Result<AdbPullResult, String> {
    let cancelled = || cancel.load(Ordering::Relaxed);
    let mut guard = AdbServerGuard::acquire(adb);
    guard.mark_invoked();
    connect_open_addrs(adb, connect_addrs);

    let devices_out = run_adb(adb, &["devices"])?;
    let devices = parse_adb_devices(&devices_out);
    if devices.is_empty() {
        return Err(
            "연결된 기기나 에뮬레이터가 없습니다. 에뮬레이터가 켜져 있는지, 휴대폰의 USB 디버깅이 허용됐는지 확인해 주세요."
                .into(),
        );
    }
    let devices = if target_serial.is_none() { deduplicate_devices(adb, devices, connect_addrs) } else { devices };
    let serial = select_device(adb, &devices, target_serial, filter)?;
    let serial = serial.as_str();

    let mut notices = Vec::new();
    let mut extra_dlc_files = Vec::new();
    let mut seen_dlc_names = BTreeSet::new();
    let dlc_dir = staging_dir.join("downloaded");
    std::fs::create_dir_all(&dlc_dir).map_err(|e| format!("임시 폴더를 만들지 못했습니다: {e}"))?;

    // Route 1: external app folder readable via adb without root.
    for remote_dir in EXTERNAL_DLC_DIRS {
        let Ok(out) = new_cmd(adb).args(["-s", serial, "shell", "ls", "-1", remote_dir]).output() else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        for entry in String::from_utf8_lossy(&out.stdout).lines().map(str::trim) {
            if cancelled()
                || !is_complete_dlc_name(entry)
                || !crate::archive::is_safe_id(entry)
                || seen_dlc_names.contains(entry)
            {
                continue;
            }
            let remote_file = format!("{remote_dir}/{entry}");
            let local_file = dlc_dir.join(entry);
            if let Ok(pr) =
                new_cmd(adb).args(["-s", serial, "pull", &remote_file, &local_file.to_string_lossy()]).output()
                && pr.status.success()
                && local_file.is_file()
            {
                seen_dlc_names.insert(entry.to_string());
                extra_dlc_files.push(local_file);
            }
        }
    }

    // Route 2: internal app storage (`getFilesDir()`), only if root is ALREADY enabled.
    let root_mode = detect_existing_root(adb, serial);
    let mut root_manager = None;
    let mut voice_names = BTreeMap::new();
    let mut internal_count = 0usize;
    let mut failed = BTreeSet::new();
    match root_mode {
        RootMode::Direct | RootMode::Su => {
            for remote_dir in INTERNAL_DLC_DIRS {
                let ls_cmd = format!("ls -1 {}", shell_single_quote(remote_dir));
                let Some(listing) = run_root_stdout(adb, serial, root_mode, &ls_cmd) else {
                    continue;
                };
                for entry in listing.lines().map(str::trim) {
                    if cancelled()
                        || !is_complete_dlc_name(entry)
                        || !crate::archive::is_safe_id(entry)
                        || seen_dlc_names.contains(entry)
                    {
                        continue;
                    }
                    let remote_file = format!("{remote_dir}/{entry}");
                    let local_file = dlc_dir.join(entry);
                    // Only a copy as long as the device's file counts; a root shell's error text does not.
                    let copied = remote_file_size(adb, serial, root_mode, &remote_file)
                        .filter(|&size| size > 0)
                        .is_some_and(|size| {
                            read_root_file(adb, serial, root_mode, &remote_file).is_some_and(|bytes| {
                                bytes.len() as u64 == size && std::fs::write(&local_file, &bytes).is_ok()
                            })
                        });
                    if copied {
                        seen_dlc_names.insert(entry.to_string());
                        extra_dlc_files.push(local_file);
                        failed.remove(entry);
                        internal_count += 1;
                    } else {
                        failed.insert(entry.to_string());
                    }
                }
            }
            if !cancelled() {
                voice_names = read_app_voice_names(adb, serial, root_mode);
            }
            if internal_count > 0 {
                notices.push(crate::strings::internal_pulled(internal_count));
            } else if failed.is_empty() {
                notices.push(
                    "앱 내부 저장소를 열었지만 받은 목소리(.dlc)가 없습니다. 카카오내비 앱에서 원하는 목소리를 받은 뒤 다시 실행해 주세요."
                        .into(),
                );
            }
            if !failed.is_empty() {
                notices.push(crate::strings::internal_failed(failed.len()));
            }
        }
        RootMode::None => {
            root_manager = detect_root_manager(adb, serial);
            if let Some(manager) = root_manager {
                notices.push(crate::strings::notice_internal_root_manager(manager));
            } else {
                notices.push(crate::strings::NOTICE_INTERNAL_NO_ROOT.into());
            }
        }
    }

    // Also pull the installed app's own APKs for the bundled default voice and effects.
    let mut apk_files = Vec::new();
    if let Ok(pm_out) = run_adb(adb, &["-s", serial, "shell", "pm", "path", KAKAONAVI_PACKAGE]) {
        let remote_apks = parse_pm_paths(&pm_out);
        if !remote_apks.is_empty() {
            let apk_dir = staging_dir.join("apks");
            std::fs::create_dir_all(&apk_dir).map_err(|e| format!("임시 폴더를 만들지 못했습니다: {e}"))?;
            for (idx, remote) in remote_apks.iter().enumerate() {
                if cancelled() {
                    break;
                }
                let file_name = remote
                    .rsplit('/')
                    .next()
                    .filter(|n| n.ends_with(".apk"))
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("split_{idx}.apk"));
                let local = apk_dir.join(format!("{idx}_{file_name}"));
                if run_adb(adb, &["-s", serial, "pull", remote, &local.to_string_lossy()]).is_ok() {
                    apk_files.push(local);
                }
            }
        }
    }

    if apk_files.is_empty() && extra_dlc_files.is_empty() && !cancelled() {
        return Err(format!(
            "기기({serial})에서 카카오내비({KAKAONAVI_PACKAGE}) 앱과 받은 목소리를 찾지 못했습니다. 앱 설치 여부를 확인해 주세요."
        ));
    }

    Ok(AdbPullResult {
        serial: serial.to_string(),
        apk_files,
        extra_dlc_files,
        voice_names,
        notices,
        used_root: root_mode != RootMode::None,
        failed_voices: failed.len(),
        root_manager,
    })
}

fn select_device(
    adb: &Path,
    devices: &[DeviceInfo],
    target_serial: Option<&str>,
    filter: DeviceFilter,
) -> Result<String, String> {
    if let Some(wanted) = target_serial {
        let dev = devices
            .iter()
            .find(|d| d.serial == wanted)
            .ok_or_else(|| format!("선택한 기기({wanted})를 찾을 수 없습니다."))?;
        if dev.state != "device" {
            return Err(format!(
                "선택한 기기({wanted})를 사용할 수 없습니다 (상태: {}). 휴대폰 화면에서 'USB 디버깅 허용'을 눌러 주세요.",
                dev.state
            ));
        }
        return Ok(dev.serial.clone());
    }
    let ready: Vec<&DeviceInfo> = devices
        .iter()
        .filter(|d| d.state == "device")
        .filter(|d| match filter {
            DeviceFilter::Any => true,
            DeviceFilter::PhoneOnly => !is_emulator_serial(&d.serial),
            DeviceFilter::EmulatorOnly => is_emulator_serial(&d.serial),
        })
        .collect();
    if ready.is_empty() {
        let states: Vec<String> = devices.iter().map(|d| format!("{} ({})", d.serial, d.state)).collect();
        let kind = match filter {
            DeviceFilter::Any => "기기가",
            DeviceFilter::PhoneOnly => "휴대폰이",
            DeviceFilter::EmulatorOnly => "에뮬레이터가",
        };
        let hint = if filter != DeviceFilter::EmulatorOnly && devices.iter().any(|d| d.state == "unauthorized") {
            " 휴대폰 화면에서 'USB 디버깅 허용'을 눌러 주세요."
        } else {
            ""
        };
        return Err(format!("사용 가능한 {kind} 없습니다: {}.{hint}", states.join(", ")));
    }
    if ready.len() == 1 {
        return Ok(ready[0].serial.clone());
    }
    for dev in &ready {
        if let Ok(pm_out) = run_adb(adb, &["-s", &dev.serial, "shell", "pm", "path", KAKAONAVI_PACKAGE])
            && !parse_pm_paths(&pm_out).is_empty()
        {
            return Ok(dev.serial.clone());
        }
    }
    Ok(ready[0].serial.clone())
}

/// Single-quote a command or path for a remote POSIX shell (`adb shell su -c '...'`).
pub fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Group ready serials by `/proc/sys/kernel/random/boot_id` so one device appears once.
/// Prefers the earliest serial in `preferred_addrs`, then USB over Wi-Fi, then `host:port` over `emulator-*`.
/// Non-ready devices and serials whose `boot_id` cannot be read are kept as they are.
pub fn deduplicate_devices(adb: &Path, devices: Vec<DeviceInfo>, preferred_addrs: &[String]) -> Vec<DeviceInfo> {
    let mut out: Vec<DeviceInfo> = Vec::new();
    let mut by_boot: HashMap<String, (usize, (u8, usize))> = HashMap::new();

    for dev in devices {
        if dev.state != "device" {
            out.push(dev);
            continue;
        }
        let Some(boot_id) = read_boot_id(adb, &dev.serial) else {
            out.push(dev);
            continue;
        };
        let rank = serial_rank(&dev.serial, preferred_addrs);
        if let Some((slot, best_rank)) = by_boot.get_mut(&boot_id) {
            if rank < *best_rank {
                *best_rank = rank;
                out[*slot] = dev;
            }
        } else {
            let slot = out.len();
            by_boot.insert(boot_id, (slot, rank));
            out.push(dev);
        }
    }
    out
}

fn serial_rank(serial: &str, preferred_addrs: &[String]) -> (u8, usize) {
    if let Some(idx) = preferred_addrs.iter().position(|a| a == serial) {
        return (0, idx);
    }
    if !is_emulator_serial(serial) && !serial.contains(':') {
        return (1, 0);
    }
    if serial.starts_with("127.0.0.1:") || serial.starts_with("localhost:") {
        return (2, 0);
    }
    if !is_emulator_serial(serial) {
        return (3, 0);
    }
    (4, 0)
}

/// The id of the running boot, which changes when the device restarts.
pub fn read_boot_id(adb: &Path, serial: &str) -> Option<String> {
    let out = new_cmd(adb).args(["-s", serial, "shell", "cat", "/proc/sys/kernel/random/boot_id"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    Some(id)
}

pub fn detect_root_manager(adb: &Path, serial: &str) -> Option<&'static str> {
    for &(pkg, name) in ROOT_MANAGERS {
        if let Ok(pm_out) = run_adb(adb, &["-s", serial, "shell", "pm", "path", pkg])
            && !parse_pm_paths(&pm_out).is_empty()
        {
            return Some(name);
        }
    }
    None
}

pub fn detect_existing_root(adb: &Path, serial: &str) -> RootMode {
    if let Ok(out) = new_cmd(adb).args(["-s", serial, "shell", "id"]).output()
        && out.status.success()
        && String::from_utf8_lossy(&out.stdout).contains("uid=0")
    {
        return RootMode::Direct;
    }
    if let Ok(out) = new_cmd(adb).args(["-s", serial, "shell", "su", "-c", "id"]).output()
        && out.status.success()
        && String::from_utf8_lossy(&out.stdout).contains("uid=0")
    {
        return RootMode::Su;
    }
    RootMode::None
}

fn run_root_stdout(adb: &Path, serial: &str, mode: RootMode, cmd: &str) -> Option<String> {
    let out = match mode {
        RootMode::Direct => new_cmd(adb).args(["-s", serial, "shell", cmd]).output().ok()?,
        RootMode::Su => {
            let quoted = shell_single_quote(cmd);
            new_cmd(adb).args(["-s", serial, "shell", "su", "-c", &quoted]).output().ok()?
        }
        RootMode::None => return None,
    };
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn remote_file_size(adb: &Path, serial: &str, mode: RootMode, remote_file: &str) -> Option<u64> {
    if !is_safe_remote_path(remote_file) {
        return None;
    }
    let cmd = format!("wc -c < {}", shell_single_quote(remote_file));
    let out = run_root_stdout(adb, serial, mode, &cmd)?;
    out.split_whitespace().next()?.parse::<u64>().ok()
}

fn is_safe_remote_path(path: &str) -> bool {
    !path.is_empty() && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
}

fn read_root_file(adb: &Path, serial: &str, mode: RootMode, remote_file: &str) -> Option<Vec<u8>> {
    if !is_safe_remote_path(remote_file) {
        return None;
    }
    let out = match mode {
        RootMode::Direct => new_cmd(adb).args(["-s", serial, "exec-out", "cat", remote_file]).output().ok()?,
        RootMode::Su => {
            // Must be passed as one argument without inner quotes around the path;
            // otherwise adb/su wraps it again and returns shell error text on stdout.
            let su_cmd = format!("su -c 'cat {remote_file}'");
            new_cmd(adb).args(["-s", serial, "exec-out", &su_cmd]).output().ok()?
        }
        RootMode::None => return None,
    };
    out.status.success().then_some(out.stdout)
}

/// Whether Android on `serial` has finished booting.
pub fn is_boot_completed(adb: &Path, serial: &str) -> bool {
    run_adb(adb, &["-s", serial, "shell", "getprop", "sys.boot_completed"]).is_ok_and(|out| out.trim() == "1")
}

/// Drop a network device's connection, so that a stale "offline" entry is not kept after it restarts.
pub fn disconnect(adb: &Path, serial: &str) {
    if serial.contains(':') {
        let _ = new_cmd(adb).args(["disconnect", serial]).output();
    }
}

/// Check whether KakaoNavi is installed on `serial`.
pub fn is_kakaonavi_installed(adb: &Path, serial: &str) -> bool {
    run_adb(adb, &["-s", serial, "shell", "pm", "path", KAKAONAVI_PACKAGE])
        .is_ok_and(|out| !parse_pm_paths(&out).is_empty())
}

/// Open KakaoNavi on `serial`.
pub fn launch_kakaonavi(adb: &Path, serial: &str) -> bool {
    new_cmd(adb)
        .args(["-s", serial, "shell", "monkey", "-p", KAKAONAVI_PACKAGE, "-c", "android.intent.category.LAUNCHER", "1"])
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Open KakaoNavi's Play Store page on `serial`.
pub fn open_kakaonavi_store(adb: &Path, serial: &str) -> bool {
    let url = format!("market://details?id={KAKAONAVI_PACKAGE}");
    new_cmd(adb)
        .args(["-s", serial, "shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", &url])
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Whether at least one downloaded voice is visible: in the external app folder, or with root in internal storage.
pub fn has_downloaded_dlc_files(adb: &Path, serial: &str, mode: RootMode) -> bool {
    let has_voice = |listing: &str| {
        listing.lines().map(str::trim).any(|e| is_complete_dlc_name(e) && crate::archive::is_safe_id(e))
    };
    let external = EXTERNAL_DLC_DIRS
        .iter()
        .any(|dir| run_adb(adb, &["-s", serial, "shell", "ls", "-1", dir]).is_ok_and(|listing| has_voice(&listing)));
    external
        || INTERNAL_DLC_DIRS.iter().any(|dir| {
            let ls_cmd = format!("ls -1 {}", shell_single_quote(dir));
            run_root_stdout(adb, serial, mode, &ls_cmd).is_some_and(|listing| has_voice(&listing))
        })
}

/// Extract `id -> name` pairs for `navigation_voice` objects from KakaoNavi's WebView HTTP cache.
/// Reads only `id` and `name`; ignores URLs, hashes, and everything else.
pub fn read_app_voice_names(adb: &Path, serial: &str, mode: RootMode) -> BTreeMap<String, String> {
    let cmd = format!("grep -al navigation_voice {}/* 2>/dev/null || true", shell_single_quote(INTERNAL_CACHE_DIR));
    let Some(list_out) = run_root_stdout(adb, serial, mode, &cmd) else {
        return BTreeMap::new();
    };
    let mut names = BTreeMap::new();
    for line in list_out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let cat_cmd = format!("cat {}", shell_single_quote(line));
        let out = match mode {
            RootMode::Direct => new_cmd(adb).args(["-s", serial, "exec-out", &cat_cmd]).output().ok(),
            RootMode::Su => {
                let su_cmd = format!("su -c {}", shell_single_quote(&cat_cmd));
                new_cmd(adb).args(["-s", serial, "exec-out", &su_cmd]).output().ok()
            }
            RootMode::None => None,
        };
        if let Some(o) = out
            && o.status.success()
        {
            for (id, name) in parse_voice_names_from_cache_bytes(&o.stdout) {
                names.entry(id).or_insert(name);
            }
        }
    }
    names
}

/// Scan raw cache file bytes for JSON objects containing `"dlc_type":"navigation_voice"`.
/// Extracts only `id` and `name` fields; never stores URLs or other metadata.
pub fn parse_voice_names_from_cache_bytes(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let text = String::from_utf8_lossy(bytes);
    let needle = "\"navigation_voice\"";
    let mut search_from = 0;

    while let Some(rel) = text[search_from..].find(needle) {
        let hit = search_from + rel;
        search_from = hit + needle.len();

        // Expand to enclosing `{ ... }` object.
        let Some(obj_start) = text[..hit].rfind('{') else {
            continue;
        };
        let Some(obj_end_rel) = text[hit..].find('}') else {
            continue;
        };
        let obj = &text[obj_start..=hit + obj_end_rel];
        if !obj.contains("\"dlc_type\"") {
            continue;
        }
        let Some(id) = extract_flat_json_str(obj, "id") else {
            continue;
        };
        let Some(name) = extract_flat_json_str(obj, "name") else {
            continue;
        };
        if crate::archive::is_safe_id(&id) && !name.is_empty() {
            names.entry(id).or_insert(name);
        }
    }
    names
}

fn extract_flat_json_str(obj: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = obj.find(&needle)?;
    let after = obj[pos + needle.len()..].trim_start();
    let val_start = after.strip_prefix(':')?.trim_start();
    let rest = val_start.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((i, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                match esc {
                    '"' | '\\' | '/' => out.push(esc),
                    'n' => out.push(' '),
                    'r' | 't' => out.push(' '),
                    'u' => {
                        let hex_start = i + 2;
                        if let Some(hex) = rest.get(hex_start..hex_start + 4)
                            && let Ok(code) = u16::from_str_radix(hex, 16)
                            && let Some(c) = char::from_u32(code as u32)
                        {
                            out.push(c);
                            for _ in 0..4 {
                                chars.next();
                            }
                        }
                    }
                    _ => out.push(esc),
                }
            }
        } else if ch == '"' {
            return Some(out.trim().to_string());
        } else {
            out.push(ch);
        }
    }
    None
}

fn run_adb(adb: &Path, args: &[&str]) -> Result<String, String> {
    let output =
        new_cmd(adb).args(args).output().map_err(|e| format!("adb 실행에 실패했습니다 ({}): {e}", adb.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("adb 명령 실패 ({}): {detail}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
