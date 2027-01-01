//! MuMuManager discovery/control and KernelSU UI automation helpers.
//!
//! Never changes root settings or KernelSU permissions without explicit caller consent,
//! and always restores only what it switched on.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::adb::KAKAONAVI_PACKAGE;
use crate::strings;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const KERNELSU_PACKAGE: &str = "me.weishu.kernelsu";
pub const KERNELSU_ACTIVITY: &str = "me.weishu.kernelsu/.ui.MainActivity";
pub const SHELL_PACKAGE: &str = "com.android.shell";
/// What is typed into KernelSU's search. `input text` can scramble what it types into that field, so
/// it is short and checked; the row is still matched by the whole package name.
const SEARCH_QUERY: &str = "shell";
const UI_DUMP_PATH: &str = "/sdcard/pqpnavi_ui.xml";

fn new_cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Metadata for one MuMu emulator instance from `MuMuManager.exe info -v all`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MumuInstance {
    pub index: u32,
    pub name: String,
    pub adb_port: Option<u16>,
    pub is_started: bool,
}

/// Find `MuMuManager.exe` inside emulator install roots.
pub fn find_mumu_manager(install_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in install_roots {
        let mut cur = Some(root.as_path());
        for _ in 0..4 {
            let Some(dir) = cur else { break };
            for rel in ["nx_main/MuMuManager.exe", "MuMuManager.exe", "shell/MuMuManager.exe"] {
                let cand = dir.join(rel);
                if cand.is_file() {
                    return Some(cand);
                }
            }
            cur = dir.parent();
        }
    }
    None
}

/// Parse JSON output of `MuMuManager.exe info -v all`.
///
/// Supports either a single instance object or a map of `"0": { ... }, "1": { ... }`.
pub fn parse_mumu_manager_info(json_text: &str) -> Vec<MumuInstance> {
    let mut out = Vec::new();
    let trimmed = json_text.trim();
    if !trimmed.starts_with('{') {
        return out;
    }

    // Single-object response (contains `"is_android_started"` at top level without nested digit key).
    let mut objects: Vec<(Option<u32>, &str)> = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        let Some((key, after_key)) = parse_json_string(trimmed, i) else {
            break;
        };
        let mut j = after_key;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= bytes.len() || bytes[j] != b':' {
            break;
        }
        j += 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'{' {
            let Some(end) = find_matching_brace(trimmed, j) else {
                break;
            };
            let idx = key.parse::<u32>().ok();
            objects.push((idx, &trimmed[j..=end]));
            i = end + 1;
        } else {
            // Top-level scalar -> treat entire JSON as a single instance.
            objects.clear();
            objects.push((extract_json_u32(trimmed, "index"), trimmed));
            break;
        }
    }

    for (key_idx, obj) in objects {
        let Some(index) = key_idx.or_else(|| extract_json_u32(obj, "index")) else {
            continue;
        };
        let name = extract_json_string(obj, "name").unwrap_or_else(|| format!("MuMu #{index}"));
        let adb_port = extract_json_u32(obj, "adb_port").and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0);
        let is_started = extract_json_bool(obj, "is_android_started").unwrap_or(false);
        out.push(MumuInstance { index, name, adb_port, is_started });
    }
    out.sort_by_key(|inst| inst.index);
    out
}

/// Parse JSON output of `MuMuManager.exe setting -v N -k root_permission`.
pub fn parse_mumu_root_setting(json_text: &str) -> Option<bool> {
    if let Some(val) = extract_json_string(json_text, "root_permission") {
        return match val.to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        };
    }
    extract_json_bool(json_text, "root_permission")
}

/// MuMuManager error code returned when `MuMuNxMain.exe` is not yet ready to accept connections.
pub const MUMU_ERR_MAINNX_CONNECT: i32 = -503;

fn mumu_error_detail(out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let code = extract_json_i32(&stdout, "errcode");
    let msg = extract_json_string(&stdout, "errmsg").filter(|s| !s.is_empty());
    match (code, msg) {
        (Some(c), Some(m)) => format!("errcode {c}: {m}"),
        (Some(c), None) => format!("errcode {c}"),
        (None, Some(m)) => m,
        (None, None) => stdout.trim().to_string(),
    }
}

/// Run `MuMuManager.exe info -v all`.
pub fn mumu_list_instances(mgr: &Path) -> Result<Vec<MumuInstance>, String> {
    let out = new_cmd(mgr)
        .args(["info", "-v", "all"])
        .output()
        .map_err(|e| format!("MuMuManager 실행 실패 ({}): {e}", mgr.display()))?;
    if !out.status.success() {
        return Err(format!("MuMuManager info 실패: {}", mumu_error_detail(&out)));
    }
    Ok(parse_mumu_manager_info(&String::from_utf8_lossy(&out.stdout)))
}

/// Query `root_permission` for a MuMu instance.
pub fn mumu_get_root_permission(mgr: &Path, index: u32) -> Result<bool, String> {
    let idx = index.to_string();
    let out = new_cmd(mgr)
        .args(["setting", "-v", &idx, "-k", "root_permission"])
        .output()
        .map_err(|e| format!("MuMuManager 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err(format!("MuMu root_permission 조회 실패: {}", mumu_error_detail(&out)));
    }
    parse_mumu_root_setting(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| {
        format!("MuMu root_permission 응답을 해석하지 못했습니다: {}", String::from_utf8_lossy(&out.stdout).trim())
    })
}

/// Set `root_permission` for a MuMu instance.
pub fn mumu_set_root_permission(mgr: &Path, index: u32, enabled: bool) -> Result<(), String> {
    let idx = index.to_string();
    let val = if enabled { "true" } else { "false" };
    let out = new_cmd(mgr)
        .args(["setting", "-v", &idx, "-k", "root_permission", "-val", val])
        .output()
        .map_err(|e| format!("MuMuManager 실행 실패: {e}"))?;
    if !out.status.success() {
        return Err(format!("MuMu root_permission 변경 실패: {}", mumu_error_detail(&out)));
    }
    Ok(())
}

/// Run `MuMuManager.exe control -v N <action>` (`launch`, `shutdown`, `restart`).
pub fn mumu_control(mgr: &Path, index: u32, action: &str) -> Result<(), String> {
    mumu_control_with_code(mgr, index, action).map_err(|(_, msg)| msg)
}

/// Same as [`mumu_control`], also returning the JSON `errcode` (or exit code) on failure.
pub fn mumu_control_with_code(mgr: &Path, index: u32, action: &str) -> Result<(), (Option<i32>, String)> {
    let idx = index.to_string();
    let out = new_cmd(mgr)
        .args(["control", "-v", &idx, action])
        .output()
        .map_err(|e| (None, format!("MuMuManager 실행 실패: {e}")))?;
    if !out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let code = extract_json_i32(&stdout, "errcode").or_else(|| out.status.code());
        return Err((code, format!("MuMu {action} 실패: {}", mumu_error_detail(&out))));
    }
    Ok(())
}

/// Match a connected adb serial against a MuMu instance index (by `adb_port`).
pub fn find_mumu_instance_for_serial(instances: &[MumuInstance], serial: &str) -> Option<u32> {
    let port: u16 = serial.rsplit(':').next()?.parse().ok()?;
    instances.iter().find(|i| i.adb_port == Some(port)).map(|i| i.index)
}

/// Parse the focused display ID for a package from `dumpsys activity activities`.
pub fn parse_focused_display_id(dumpsys: &str, package: &str) -> Option<u32> {
    let mut current_display: Option<u32> = None;
    for line in dumpsys.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Display #") {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            current_display = digits.parse().ok();
        }
        if (trimmed.contains("topResumedActivity=") || trimmed.contains("ResumedActivity:"))
            && trimmed.contains(package)
        {
            return current_display;
        }
    }
    None
}

/// A parsed UI node from Android `uiautomator dump` XML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiNode {
    pub text: String,
    pub content_desc: String,
    pub resource_id: String,
    pub class_name: String,
    pub package_name: String,
    pub checkable: bool,
    pub checked: bool,
    pub bounds: Option<(i32, i32, i32, i32)>,
}

impl UiNode {
    pub fn center(&self) -> Option<(i32, i32)> {
        let (x1, y1, x2, y2) = self.bounds?;
        if x2 <= x1 || y2 <= y1 {
            return None;
        }
        Some(((x1 + x2) / 2, (y1 + y2) / 2))
    }
}

/// Parse `<node ... />` elements from a `uiautomator dump` XML string.
pub fn parse_ui_nodes(xml: &str) -> Vec<UiNode> {
    let mut nodes = Vec::new();
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find("<node ") {
        let start = pos + rel + 6;
        let Some(end_rel) = xml[start..].find('>') else {
            break;
        };
        let attrs = &xml[start..start + end_rel];
        let checkable = extract_xml_attr(attrs, "checkable").as_deref() == Some("true");
        let checked = extract_xml_attr(attrs, "checked").as_deref() == Some("true");
        let bounds = extract_xml_attr(attrs, "bounds").and_then(|b| parse_bounds(&b));
        nodes.push(UiNode {
            text: extract_xml_attr(attrs, "text").unwrap_or_default(),
            content_desc: extract_xml_attr(attrs, "content-desc").unwrap_or_default(),
            resource_id: extract_xml_attr(attrs, "resource-id").unwrap_or_default(),
            class_name: extract_xml_attr(attrs, "class").unwrap_or_default(),
            package_name: extract_xml_attr(attrs, "package").unwrap_or_default(),
            checkable,
            checked,
            bounds,
        });
        pos = start + end_rel + 1;
    }
    nodes
}

/// Nodes of one display from a `uiautomator dump --windows` XML (`id` is `None` for a plain dump).
#[derive(Clone, Debug)]
pub struct UiDisplay {
    pub id: Option<u32>,
    pub nodes: Vec<UiNode>,
}

/// Split a dump into its `<display id="N">` groups; a plain dump is one group without an id.
pub fn parse_ui_displays(xml: &str) -> Vec<UiDisplay> {
    const OPEN: &str = "<display id=\"";
    let starts: Vec<usize> = xml.match_indices(OPEN).map(|(i, _)| i).collect();
    if starts.is_empty() {
        return vec![UiDisplay { id: None, nodes: parse_ui_nodes(xml) }];
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let end = starts.get(n + 1).copied().unwrap_or(xml.len());
            let digits: String = xml[start + OPEN.len()..end].chars().take_while(char::is_ascii_digit).collect();
            UiDisplay { id: digits.parse().ok(), nodes: parse_ui_nodes(&xml[start..end]) }
        })
        .collect()
}

/// Labels KernelSU shows for its superuser tab and switch, its home tab and every tab.
const SUPERUSER_LABELS: &[&str] = &["슈퍼유저", "Superuser"];
const HOME_LABELS: &[&str] = &["홈", "Home"];
const TAB_LABELS: &[&str] = &["홈", "Home", "슈퍼유저", "Superuser", "모듈", "Module", "Modules", "설정", "Settings"];

fn is_ksu(node: &UiNode) -> bool {
    node.package_name == KERNELSU_PACKAGE
}

fn labelled(node: &UiNode, labels: &[&str]) -> bool {
    labels.iter().any(|l| node.text == *l || node.content_desc == *l)
}

fn is_text_field(node: &UiNode) -> bool {
    node.class_name.ends_with("EditText")
}

/// On the KernelSU app profile page for `com.android.shell`, confirm both `com.android.shell`
/// and the superuser label are visible and there is exactly one `checkable="true"` switch node.
pub fn find_kernelsu_shell_switch(nodes: &[UiNode]) -> Option<(i32, i32, bool)> {
    let has_shell = nodes.iter().any(|n| is_ksu(n) && !is_text_field(n) && labelled(n, &[SHELL_PACKAGE]));
    let has_superuser = nodes.iter().any(|n| is_ksu(n) && labelled(n, SUPERUSER_LABELS));
    if !has_shell || !has_superuser {
        return None;
    }
    let checkables: Vec<&UiNode> = nodes.iter().filter(|n| is_ksu(n) && n.checkable && n.center().is_some()).collect();
    if checkables.len() != 1 {
        return None;
    }
    let (x, y) = checkables[0].center()?;
    Some((x, y, checkables[0].checked))
}

/// What the KernelSU screen in front asks for next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelSuStep {
    /// The Shell app profile with its superuser switch.
    ShellSwitch {
        x: i32,
        y: i32,
        checked: bool,
    },
    /// An empty search field, waiting for the query.
    TypeSearch,
    /// The search field holds something else than the query and shows no Shell entry.
    RetypeSearch {
        len: usize,
    },
    /// The `com.android.shell` entry in the list or in the search results.
    ShellRow {
        x: i32,
        y: i32,
    },
    /// A tab page with content; the superuser tab is at this point.
    SuperuserTab {
        x: i32,
        y: i32,
    },
    /// Only the tabs are exposed (a bottom bar, or a side rail in landscape): KernelSU hides its
    /// superuser list from accessibility. The superuser tab is at this point, and `label_height`
    /// scales the guess for where the search field is.
    TabBarOnly {
        x: i32,
        y: i32,
        label_height: i32,
    },
    Unknown,
}

pub fn kernelsu_step(nodes: &[UiNode]) -> KernelSuStep {
    if let Some((x, y, checked)) = find_kernelsu_shell_switch(nodes) {
        return KernelSuStep::ShellSwitch { x, y, checked };
    }
    let search = nodes.iter().find(|n| is_ksu(n) && is_text_field(n));
    if search.is_some_and(|n| n.text.is_empty()) {
        return KernelSuStep::TypeSearch;
    }
    let row = nodes
        .iter()
        .filter(|n| is_ksu(n) && !is_text_field(n) && labelled(n, &[SHELL_PACKAGE]))
        .find_map(UiNode::center);
    if let Some((x, y)) = row {
        return KernelSuStep::ShellRow { x, y };
    }
    if let Some(field) = search.filter(|n| n.text != SEARCH_QUERY) {
        return KernelSuStep::RetypeSearch { len: field.text.chars().count() };
    }
    // A tab page is recognised by both tab labels; another app's profile page also says "superuser"
    // next to a switch, and must never be taken for the tab.
    let on_tabs = nodes.iter().any(|n| is_ksu(n) && labelled(n, HOME_LABELS));
    if search.is_some() || !on_tabs || nodes.iter().any(|n| is_ksu(n) && n.checkable) {
        return KernelSuStep::Unknown;
    }
    // The tab is the last of the superuser labels: a page title above it says the same.
    let Some(tab) = nodes
        .iter()
        .filter(|n| is_ksu(n) && labelled(n, SUPERUSER_LABELS) && n.center().is_some())
        .max_by_key(|n| n.bounds.map_or(0, |b| b.1))
    else {
        return KernelSuStep::Unknown;
    };
    let (Some((_, tab_top, _, tab_bottom)), Some((x, y))) = (tab.bounds, tab.center()) else {
        return KernelSuStep::Unknown;
    };
    let has_content =
        nodes.iter().any(|n| is_ksu(n) && !n.text.is_empty() && !labelled(n, TAB_LABELS) && n.center().is_some());
    if has_content {
        KernelSuStep::SuperuserTab { x, y }
    } else {
        KernelSuStep::TabBarOnly { x, y, label_height: tab_bottom - tab_top }
    }
}

/// Search field centre, in tenths of a tab-label height below the window top, tried in this order.
const SEARCH_FIELD_GUESSES: &[i32] = &[82, 100, 65];
const KERNELSU_STEPS: usize = 30;
const KERNELSU_PAUSE: Duration = Duration::from_millis(700);

/// Turn KernelSU's `com.android.shell` superuser switch on or off through its own screen and verify
/// with `su -c id`. `cancel` stops it between steps. `tapped` is set to `true` before tapping the
/// switch to change its state. A failure leaves what the screen showed in `log_dir`.
pub fn set_kernelsu_shell_permission(
    adb: &Path,
    serial: &str,
    enable: bool,
    cancel: &AtomicBool,
    tapped: &mut bool,
    log_dir: &Path,
) -> Result<(), String> {
    let mut trace = ScreenTrace::new();
    let boot = query_boot_completed(adb, serial);
    trace.note(&format!("boot_completed={boot}"));
    // A fresh start always shows the home tab.
    let stop_out = adb_shell_captured(adb, serial, &["am", "force-stop", KERNELSU_PACKAGE]);
    trace.note(&format!("am force-stop: {stop_out}"));
    if boot == "1" {
        let (ok, _, start_out) = start_kernelsu_activity(adb, serial);
        trace.note(&format!("am start #1 ok={ok}: {start_out}"));
    } else {
        trace.note("am start #1 skipped: boot not completed");
    }
    let mut result = drive_kernelsu(adb, serial, enable, cancel, tapped, &mut trace, boot == "1");
    if let Err(message) = &mut result
        && !cancel.load(Ordering::Relaxed)
        && let Some(file) =
            trace.save(adb, serial, log_dir, if enable { "kernelsu-on" } else { "kernelsu-off" }, message)
    {
        *message = format!("{message}\n{}", strings::screen_evidence(&file.display().to_string()));
    }
    adb_shell(adb, serial, &["am", "force-stop", KERNELSU_PACKAGE]);
    result
}

/// What the KernelSU walk saw at each step, written out only when it fails. Screens of other apps
/// are named by package only, so that nothing they show is kept.
struct ScreenTrace {
    started: Instant,
    text: String,
    screen: String,
    display: Option<u32>,
}

impl ScreenTrace {
    fn new() -> Self {
        Self { started: Instant::now(), text: String::new(), screen: String::new(), display: None }
    }

    fn note(&mut self, message: &str) {
        let _ = writeln!(self.text, "+{:.1}s {message}", self.started.elapsed().as_secs_f32());
    }

    fn resumed(&mut self, lines: &[String]) {
        if lines.is_empty() {
            self.note("resumed: (none)");
        }
        for line in lines {
            self.note(&format!("resumed: {line}"));
        }
    }

    fn record(&mut self, step: &str, displays: &[UiDisplay]) {
        let mut screen = String::new();
        for display in displays {
            let (shown, others): (Vec<&UiNode>, Vec<&UiNode>) = display.nodes.iter().partition(|n| {
                is_ksu(n) || n.package_name == "android" || n.package_name.ends_with("permissioncontroller")
            });
            let _ = writeln!(screen, "  display {:?}", display.id);
            if !others.is_empty() {
                let mut packages: Vec<&str> = others.iter().map(|n| n.package_name.as_str()).collect();
                packages.sort_unstable();
                packages.dedup();
                let _ = writeln!(screen, "    {}", packages.join(" "));
            }
            for n in shown {
                if n.text.is_empty() && n.content_desc.is_empty() && !n.checkable && !is_text_field(n) {
                    continue;
                }
                let checked = if n.checkable { format!(" checked={}", n.checked) } else { String::new() };
                let _ = writeln!(
                    screen,
                    "    {} {} text={:?} desc={:?} {:?}{checked}",
                    n.package_name, n.class_name, n.text, n.content_desc, n.bounds
                );
            }
        }
        let _ = writeln!(self.text, "+{:.1}s {step}", self.started.elapsed().as_secs_f32());
        if displays.is_empty() {
            self.text.push_str("  (no screen dump)\n");
        } else if screen != self.screen {
            self.text.push_str(&screen);
            self.screen = screen;
        }
    }

    /// Write the trace, and a picture if KernelSU was in front at the last look; the trace file on success.
    fn save(&self, adb: &Path, serial: &str, dir: &Path, kind: &str, error: &str) -> Option<PathBuf> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let name = format!("{kind}-{stamp}");
        std::fs::create_dir_all(dir).ok()?;
        let boot = query_boot_completed(adb, serial);
        let resumed = query_resumed_activities(adb, serial);
        let mut body = format!("{error}\n{}", self.text);
        let _ = writeln!(body, "boot_completed={boot}");
        if resumed.is_empty() {
            body.push_str("resumed_activities: (none)\n");
        } else {
            body.push_str("resumed_activities:\n");
            for line in resumed {
                let _ = writeln!(body, "  {line}");
            }
        }
        let file = dir.join(format!("{name}.txt"));
        std::fs::write(&file, body).ok()?;
        if let Some(png) = self.display.and_then(|id| screenshot(adb, serial, id)) {
            let _ = std::fs::write(dir.join(format!("{name}.png")), png);
        }
        Some(file)
    }
}

/// A PNG of one logical display (MuMu gives each app its own); none when that display is not found.
fn screenshot(adb: &Path, serial: &str, display: u32) -> Option<Vec<u8>> {
    let out = new_cmd(adb).args(["-s", serial, "shell", "dumpsys", "display"]).output().ok()?;
    let physical = parse_physical_display_id(&String::from_utf8_lossy(&out.stdout), display);
    if physical.is_none() && display != 0 {
        return None;
    }
    let mut cmd = new_cmd(adb);
    cmd.args(["-s", serial, "exec-out", "screencap", "-p"]);
    if let Some(physical) = &physical {
        cmd.args(["-d", physical]);
    }
    let out = cmd.output().ok()?;
    out.stdout.starts_with(b"\x89PNG").then_some(out.stdout)
}

/// The id `screencap` knows a logical display by, from `dumpsys display`.
pub fn parse_physical_display_id(dumpsys: &str, display: u32) -> Option<String> {
    let needle = format!("displayId={display}, uniqueId='local:");
    let rest = &dumpsys[dumpsys.find(&needle)? + needle.len()..];
    Some(rest.chars().take_while(char::is_ascii_digit).collect())
}

fn drive_kernelsu(
    adb: &Path,
    serial: &str,
    enable: bool,
    cancel: &AtomicBool,
    tapped: &mut bool,
    trace: &mut ScreenTrace,
    started_once: bool,
) -> Result<(), String> {
    let mut opened_tab = false;
    let mut typed = false;
    let mut guesses = 0;
    let mut ksu_display = None;
    let mut off_waits = 0u8;
    let mut start_attempts: u32 = u32::from(started_once);
    let mut missing_streak: u32 = 0;
    for _ in 0..KERNELSU_STEPS {
        if cancel.load(Ordering::Relaxed) {
            return Err(strings::AUTO_CANCELLED.into());
        }
        thread::sleep(KERNELSU_PAUSE);
        let displays = dump_ui(adb, serial)?;
        let Some(display) = displays.iter().find(|d| d.nodes.iter().any(is_ksu)) else {
            trace.display = None;
            trace.record("KernelSU not in front", &displays);
            // A system permission question KernelSU raised itself is closed, never answered.
            let dialog = displays.iter().any(|d| {
                d.id == ksu_display && d.nodes.iter().any(|n| n.package_name.ends_with("permissioncontroller"))
            });
            if ksu_display.is_some() && dialog {
                input(adb, serial, ksu_display, &["keyevent", "KEYCODE_BACK"])?;
                continue;
            }
            missing_streak += 1;
            if start_attempts == 0 || missing_streak >= 2 {
                let boot = query_boot_completed(adb, serial);
                if boot == "1" {
                    trace.resumed(&query_resumed_activities(adb, serial));
                    start_attempts += 1;
                    let (ok, _, start_out) = start_kernelsu_activity(adb, serial);
                    trace.note(&format!("am start #{start_attempts} ok={ok}: {start_out}"));
                    missing_streak = 0;
                    // A restarted app is back on its first page.
                    (opened_tab, typed, guesses) = (false, false, 0);
                } else {
                    trace.note(&format!("retry skipped: boot_completed={boot}"));
                }
            }
            continue;
        };
        missing_streak = 0;
        let id = display.id.or_else(|| query_focused_display_id(adb, serial, KERNELSU_PACKAGE));
        ksu_display = id;
        trace.display = id;
        let step = kernelsu_step(&display.nodes);
        trace.record(&format!("{step:?} opened_tab={opened_tab} typed={typed}"), &displays);
        match step {
            KernelSuStep::ShellSwitch { x, y, checked } => {
                if checked != enable {
                    if !enable && *tapped {
                        if off_waits < 5 {
                            off_waits += 1;
                            continue;
                        }
                        return Err(strings::KERNELSU_SWITCH_NOT_APPLIED.into());
                    }
                    *tapped = true;
                    tap(adb, serial, id, x, y)?;
                    if !enable {
                        continue;
                    }
                }
                return wait_su_state(adb, serial, enable);
            }
            KernelSuStep::TypeSearch => {
                input(adb, serial, id, &["text", SEARCH_QUERY])?;
                typed = true;
            }
            KernelSuStep::RetypeSearch { len } => {
                let mut keys = vec!["keyevent", "KEYCODE_MOVE_END"];
                keys.resize(keys.len() + len, "KEYCODE_DEL");
                input(adb, serial, id, &keys)?;
            }
            KernelSuStep::ShellRow { x, y } => tap(adb, serial, id, x, y)?,
            KernelSuStep::SuperuserTab { x, y } => {
                tap(adb, serial, id, x, y)?;
                opened_tab = true;
            }
            KernelSuStep::TabBarOnly { x, y, label_height } => {
                let window = display.nodes.iter().find(|n| is_ksu(n)).and_then(|n| n.bounds);
                if !opened_tab {
                    tap(adb, serial, id, x, y)?;
                    opened_tab = true;
                } else if !typed
                    && let Some((left, top, right, _)) = window
                    && let Some(&tenths) = SEARCH_FIELD_GUESSES.get(guesses)
                {
                    tap(adb, serial, id, (left + right) / 2, top + label_height * tenths / 10)?;
                    guesses += 1;
                }
            }
            KernelSuStep::Unknown => {
                // A search-field guess that opened some other page is left again.
                if guesses > 0 && !typed && !display.nodes.iter().any(is_text_field) {
                    input(adb, serial, id, &["keyevent", "KEYCODE_BACK"])?;
                }
            }
        }
    }
    Err(strings::KERNELSU_SWITCH_NOT_FOUND.into())
}

fn wait_su_state(adb: &Path, serial: &str, enabled: bool) -> Result<(), String> {
    for _ in 0..6 {
        if su_state(adb, serial) == Some(enabled) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err(strings::KERNELSU_SWITCH_NOT_APPLIED.into())
}

/// Whether `adb shell su -c id` gives root; `None` when the device does not answer.
pub fn su_state(adb: &Path, serial: &str) -> Option<bool> {
    let shell = new_cmd(adb).args(["-s", serial, "shell", "id"]).output().ok()?;
    if !shell.status.success() {
        return None;
    }
    let out = new_cmd(adb).args(["-s", serial, "shell", "su", "-c", "id"]).output().ok()?;
    Some(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("uid=0"))
}

fn adb_shell(adb: &Path, serial: &str, args: &[&str]) {
    let _ = new_cmd(adb).args(["-s", serial, "shell"]).args(args).output();
}

fn adb_shell_captured(adb: &Path, serial: &str, args: &[&str]) -> String {
    match new_cmd(adb).args(["-s", serial, "shell"]).args(args).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().replace('\n', " ");
            let stderr = String::from_utf8_lossy(&out.stderr).trim().replace('\n', " ");
            let code = out.status.code().map_or_else(|| "?".to_string(), |c| c.to_string());
            format!("exit={code} stdout={stdout:?} stderr={stderr:?}")
        }
        Err(e) => format!("spawn_err={e}"),
    }
}

fn start_kernelsu_activity(adb: &Path, serial: &str) -> (bool, String, String) {
    start_checked(adb, serial, &["am", "start", "-n", KERNELSU_ACTIVITY])
}

/// Runs a command that opens an app: whether it reports success, its stdout, and the trace line.
fn start_checked(adb: &Path, serial: &str, args: &[&str]) -> (bool, String, String) {
    match new_cmd(adb).args(["-s", serial, "shell"]).args(args).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let has_error = stdout.contains("Error:") || stdout.contains("Exception") || stderr.contains("Error:");
            let ok = out.status.success() && !has_error;
            let code = out.status.code().map_or_else(|| "?".to_string(), |c| c.to_string());
            let out_s = stdout.trim().replace('\n', " ");
            let err_s = stderr.trim().replace('\n', " ");
            (ok, stdout.to_string(), format!("exit={code} stdout={out_s:?} stderr={err_s:?}"))
        }
        Err(e) => (false, String::new(), format!("spawn_err={e}")),
    }
}

/// An app the tool opens by itself. A start made right after a boot can be lost, so the caller
/// looks again for as long as it waits; once the app has been resumed it is left alone.
pub(crate) struct AppStart {
    kind: &'static str,
    args: Vec<String>,
    /// The package expected in front; `None` until `am start -W` names it.
    package: Option<String>,
    attempts: u32,
    shown: bool,
    unresolvable: bool,
    trace: ScreenTrace,
}

impl AppStart {
    pub(crate) fn kakaonavi() -> Self {
        let args = ["monkey", "-p", KAKAONAVI_PACKAGE, "-c", "android.intent.category.LAUNCHER", "1"];
        Self::new("kakaonavi", &args, Some(KAKAONAVI_PACKAGE))
    }

    /// KakaoNavi's store page, in whatever app the device opens it with.
    pub(crate) fn kakaonavi_store() -> Self {
        let url = format!("market://details?id={KAKAONAVI_PACKAGE}");
        Self::new("kakaonavi-store", &["am", "start", "-W", "-a", "android.intent.action.VIEW", "-d", &url], None)
    }

    fn new(kind: &'static str, args: &[&str], package: Option<&str>) -> Self {
        Self {
            kind,
            args: args.iter().map(|a| a.to_string()).collect(),
            package: package.map(str::to_string),
            attempts: 0,
            shown: false,
            unresolvable: false,
            trace: ScreenTrace::new(),
        }
    }

    /// Whether the app has been resumed; if not, it is started (again) once Android can take it.
    pub(crate) fn ensure_front(&mut self, adb: &Path, serial: &str) -> bool {
        if self.shown {
            return true;
        }
        if self.attempts > 0 {
            let resumed = query_resumed_activities(adb, serial);
            if let Some(package) = &self.package
                && resumed.iter().any(|line| line.contains(&format!(" {package}/")))
            {
                self.shown = true;
                return true;
            }
            self.trace.resumed(&resumed);
        }
        let boot = query_boot_completed(adb, serial);
        if boot != "1" {
            self.trace.note(&format!("start skipped: boot_completed={boot}"));
            return false;
        }
        self.attempts += 1;
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        let (ok, stdout, report) = start_checked(adb, serial, &args);
        if self.package.is_none() {
            self.package = stdout
                .lines()
                .find_map(|line| line.trim().strip_prefix("Activity: ")?.split_once('/'))
                .map(|(package, _)| package.to_string());
        }
        self.unresolvable = report.contains("unable to resolve Intent");
        self.trace.note(&format!("start #{} ok={ok}: {report}", self.attempts));
        false
    }

    /// Whether no app on the device can take the start at all.
    pub(crate) fn unresolvable(&self) -> bool {
        self.unresolvable
    }

    pub(crate) fn save(&self, adb: &Path, serial: &str, dir: &Path, error: &str) -> Option<PathBuf> {
        self.trace.save(adb, serial, dir, self.kind, error)
    }
}

fn query_boot_completed(adb: &Path, serial: &str) -> String {
    match new_cmd(adb).args(["-s", serial, "shell", "getprop", "sys.boot_completed"]).output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        Ok(out) => format!("exit={}", out.status.code().map_or_else(|| "?".to_string(), |c| c.to_string())),
        Err(e) => format!("err:{e}"),
    }
}

fn query_resumed_activities(adb: &Path, serial: &str) -> Vec<String> {
    let Ok(out) = new_cmd(adb).args(["-s", serial, "shell", "dumpsys", "activity", "activities"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_resumed_activities(&String::from_utf8_lossy(&out.stdout))
}

/// Collect display headers and resumed activity lines from `dumpsys activity activities`.
pub fn parse_resumed_activities(dumpsys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current_display: Option<String> = None;
    for line in dumpsys.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Display #") {
            current_display = Some(trimmed.to_string());
        } else if trimmed.contains("topResumedActivity=") || trimmed.contains("ResumedActivity:") {
            let label = current_display.as_deref().unwrap_or("Display ?");
            out.push(format!("{label}: {trimmed}"));
        }
    }
    out
}

fn query_focused_display_id(adb: &Path, serial: &str, package: &str) -> Option<u32> {
    let out = new_cmd(adb).args(["-s", serial, "shell", "dumpsys", "activity", "activities"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_focused_display_id(&String::from_utf8_lossy(&out.stdout), package)
}

/// Dump every display's windows (MuMu gives each app its own display), or the focused one on older Android.
/// A screen still animating gives no dump, and the caller looks again.
fn dump_ui(adb: &Path, serial: &str) -> Result<Vec<UiDisplay>, String> {
    adb_shell(adb, serial, &["rm", "-f", UI_DUMP_PATH]);
    let mut xml = None;
    for flags in [&["--windows"][..], &[]] {
        let mut dump = new_cmd(adb);
        dump.args(["-s", serial, "shell", "uiautomator", "dump"]).args(flags).arg(UI_DUMP_PATH);
        dump.output().map_err(|e| format!("{}: {e}", strings::SCREEN_READ_FAILED))?;
        let cat = new_cmd(adb)
            .args(["-s", serial, "shell", "cat", UI_DUMP_PATH])
            .output()
            .map_err(|e| format!("{}: {e}", strings::SCREEN_READ_FAILED))?;
        if cat.status.success() && cat.stdout.starts_with(b"<?xml") {
            xml = Some(String::from_utf8_lossy(&cat.stdout).into_owned());
            break;
        }
    }
    adb_shell(adb, serial, &["rm", "-f", UI_DUMP_PATH]);
    Ok(xml.map(|x| parse_ui_displays(&x)).unwrap_or_default())
}

fn input(adb: &Path, serial: &str, display: Option<u32>, args: &[&str]) -> Result<(), String> {
    let mut cmd = new_cmd(adb);
    cmd.args(["-s", serial, "shell", "input"]);
    if let Some(d) = display {
        cmd.args(["-d", &d.to_string()]);
    }
    let out = cmd.args(args).output().map_err(|e| format!("{}: {e}", strings::SCREEN_TAP_FAILED))?;
    if !out.status.success() {
        return Err(strings::SCREEN_TAP_FAILED.into());
    }
    Ok(())
}

fn tap(adb: &Path, serial: &str, display: Option<u32>, x: i32, y: i32) -> Result<(), String> {
    input(adb, serial, display, &["tap", &x.to_string(), &y.to_string()])
}

/// What restoring left: `failures` name what the user has to switch off by hand, `notes` inform.
#[derive(Default, Debug)]
pub struct RestoreReport {
    pub failures: Vec<String>,
    pub notes: Vec<String>,
}

/// Tracks temporary root elevation changes so they are restored on success, error, or cancel.
/// A flag is set before its change is attempted, and restoring checks the real state.
pub struct RootElevationGuard {
    adb: PathBuf,
    serial: String,
    log_dir: PathBuf,
    pub enabled_kernelsu_shell: bool,
    pub enabled_mumu_root: Option<(PathBuf, u32)>,
}

impl RootElevationGuard {
    pub fn new(adb: PathBuf, serial: String, log_dir: PathBuf) -> Self {
        Self { adb, serial, log_dir, enabled_kernelsu_shell: false, enabled_mumu_root: None }
    }

    pub fn has_changes(&self) -> bool {
        self.enabled_kernelsu_shell || self.enabled_mumu_root.is_some()
    }

    /// Restore every setting this guard changed; a second call does nothing.
    pub fn restore(&mut self) -> RestoreReport {
        let mut report = RestoreReport::default();
        if std::mem::take(&mut self.enabled_kernelsu_shell) {
            let cancel = AtomicBool::new(false);
            let off = set_kernelsu_shell_permission(&self.adb, &self.serial, false, &cancel, &mut false, &self.log_dir);
            if off.is_err() {
                report.failures.push(strings::RESTORE_KERNELSU_FAILED.into());
            }
        }
        if let Some((mgr, idx)) = self.enabled_mumu_root.take() {
            let _ = mumu_set_root_permission(&mgr, idx, false);
            if mumu_get_root_permission(&mgr, idx) == Ok(false) {
                report.notes.push(strings::RESTORE_MUMU_NEXT_BOOT.into());
            } else {
                report.failures.push(strings::restore_mumu_failed(idx));
            }
        }
        report
    }
}

impl Drop for RootElevationGuard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn parse_bounds(s: &str) -> Option<(i32, i32, i32, i32)> {
    let rest = s.strip_prefix('[')?;
    let (x1_s, rest) = rest.split_once(',')?;
    let (y1_s, rest) = rest.split_once("][")?;
    let (x2_s, rest) = rest.split_once(',')?;
    let y2_s = rest.strip_suffix(']')?;
    Some((x1_s.parse().ok()?, y1_s.parse().ok()?, x2_s.parse().ok()?, y2_s.parse().ok()?))
}

fn extract_xml_attr(attrs: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')?;
    let raw = &attrs[start..start + end];
    Some(raw.replace("&quot;", "\"").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"))
}

fn parse_json_string(s: &str, start: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            match next {
                b'"' | b'\\' | b'/' => out.push(next as char),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' if i + 5 < bytes.len() => {
                    if let Ok(code) = u16::from_str_radix(&s[i + 2..i + 6], 16)
                        && let Some(ch) = char::from_u32(code as u32)
                    {
                        out.push(ch);
                    }
                    i += 4;
                }
                _ => out.push(next as char),
            }
            i += 2;
        } else if b == b'"' {
            return Some((out, i + 1));
        } else {
            let ch = s[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

fn find_matching_brace(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

fn extract_json_string(s: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut pos = 0;
    while let Some(rel) = s[pos..].find(&needle) {
        let after = pos + rel + needle.len();
        let rest = s[after..].trim_start();
        if let Some(val_rest) = rest.strip_prefix(':') {
            let val_trimmed = val_rest.trim_start();
            if val_trimmed.starts_with('"') {
                return parse_json_string(val_trimmed, 0).map(|(v, _)| v);
            }
        }
        pos = after;
    }
    None
}

fn extract_json_u32(s: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\"");
    let mut pos = 0;
    while let Some(rel) = s[pos..].find(&needle) {
        let after = pos + rel + needle.len();
        let rest = s[after..].trim_start();
        if let Some(val_rest) = rest.strip_prefix(':') {
            let val_trimmed = val_rest.trim_start();
            let digits: String = val_trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<u32>() {
                return Some(v);
            }
        }
        pos = after;
    }
    None
}

fn extract_json_i32(s: &str, key: &str) -> Option<i32> {
    let needle = format!("\"{key}\"");
    let mut pos = 0;
    while let Some(rel) = s[pos..].find(&needle) {
        let after = pos + rel + needle.len();
        let rest = s[after..].trim_start();
        if let Some(val_rest) = rest.strip_prefix(':') {
            let val_trimmed = val_rest.trim_start();
            let num: String = val_trimmed
                .chars()
                .enumerate()
                .take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && c == '-'))
                .map(|(_, c)| c)
                .collect();
            if let Ok(v) = num.parse::<i32>() {
                return Some(v);
            }
        }
        pos = after;
    }
    None
}

fn extract_json_bool(s: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let mut pos = 0;
    while let Some(rel) = s[pos..].find(&needle) {
        let after = pos + rel + needle.len();
        let rest = s[after..].trim_start();
        if let Some(val_rest) = rest.strip_prefix(':') {
            let val_trimmed = val_rest.trim_start();
            if val_trimmed.starts_with("true") {
                return Some(true);
            }
            if val_trimmed.starts_with("false") {
                return Some(false);
            }
        }
        pos = after;
    }
    None
}
