//! A stand-in for `adb.exe` and `MuMuManager.exe` (chosen by the file name) over a folder of state
//! files, compiled by `tests/auto.rs`. The device side tokenizes command lines the way a POSIX
//! shell does, and `exec-out` escapes its arguments the way adb does.

use std::io::Write;
use std::path::{Path, PathBuf};

const PORT: u16 = 47001;
const KSU: &str = "me.weishu.kernelsu";
const NAVI: &str = "com.locnall.KimGiSa";

struct Device {
    state: PathBuf,
}

impl Device {
    fn get(&self, key: &str) -> String {
        std::fs::read_to_string(self.state.join(key)).unwrap_or_default().trim().to_string()
    }

    fn set(&self, key: &str, value: &str) {
        std::fs::write(self.state.join(key), value).unwrap();
    }

    fn log(&self, line: &str) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state.join("log"))
            .unwrap();
        writeln!(file, "{}", line.replace('\n', " ")).unwrap();
    }

    fn su_available(&self) -> bool {
        self.get("mumu_root") == "true" && self.get("ksu") == "on"
    }

    fn file(&self, remote: &str) -> PathBuf {
        let remote = remote.replacen("/data/data/", "/data/user/0/", 1);
        self.state.join("fs").join(remote.trim_start_matches('/'))
    }

    fn reboot(&self) {
        let boot: u32 = self.get("boot").parse().unwrap_or(0);
        self.set("boot", &(boot + 1).to_string());
    }
}

struct Word {
    text: String,
    quoted: bool,
}

fn tokenize(line: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    let (mut text, mut quoted, mut open) = (String::new(), false, false);
    while let Some(c) = chars.next() {
        match c {
            ' ' => {
                if open {
                    words.push(Word { text: std::mem::take(&mut text), quoted });
                    (quoted, open) = (false, false);
                }
                continue;
            }
            '\'' => {
                quoted = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    text.push(c);
                }
            }
            '\\' => text.extend(chars.next()),
            '"' => {
                quoted = true;
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                    text.push(c);
                }
            }
            c => text.push(c),
        }
        open = true;
    }
    if open {
        words.push(Word { text, quoted });
    }
    words
}

struct Out {
    stdout: Vec<u8>,
    stderr: String,
    code: i32,
}

fn ok(stdout: impl Into<Vec<u8>>) -> Out {
    Out { stdout: stdout.into(), stderr: String::new(), code: 0 }
}

fn fail(stderr: impl Into<String>, code: i32) -> Out {
    Out { stdout: Vec::new(), stderr: stderr.into(), code }
}

fn not_found(name: &str) -> Out {
    fail(format!("/system/bin/sh: {name}: inaccessible or not found\n"), 127)
}

fn sh(dev: &Device, serial: &str, line: &str, root: bool) -> Out {
    if line.contains(";id;") {
        dev.log("injected");
    }
    let words = tokenize(line);
    if let Some(or) = words.iter().position(|w| !w.quoted && w.text == "||") {
        let join = |words: &[Word]| -> Vec<String> {
            words.iter().filter(|w| w.quoted || !w.text.starts_with("2>")).map(|w| w.text.clone()).collect()
        };
        let first = command(dev, serial, &join(&words[..or]), root);
        return if first.code == 0 { first } else { command(dev, serial, &join(&words[or + 1..]), root) };
    }
    command(dev, serial, &words.into_iter().map(|w| w.text).collect::<Vec<_>>(), root)
}

fn serial_su_available(dev: &Device, serial: &str) -> bool {
    if serial == "PHONE1234" {
        return dev.get("phone") == "rooted";
    }
    if serial == "127.0.0.1:47002" {
        return dev.get("second_emu") == "rooted";
    }
    dev.su_available()
}

fn command(dev: &Device, serial: &str, words: &[String], root: bool) -> Out {
    let args: Vec<&str> = words.iter().map(String::as_str).collect();
    let private = |path: &str| path.starts_with("/data/user/") || path.starts_with("/data/data/");
    let is_phone = serial == "PHONE1234";
    match args.as_slice() {
        ["su", "-c", rest @ ..] => {
            let su_ok = if !is_phone && serial != "127.0.0.1:47002" && dev.get("su_lies_off") == "true" {
                false
            } else {
                serial_su_available(dev, serial)
            };
            if su_ok {
                sh(dev, serial, &rest.join(" "), true)
            } else {
                not_found("su")
            }
        }
        ["id"] => ok(if root { "uid=0(root) gid=0(root)\n" } else { "uid=2000(shell) gid=2000(shell)\n" }),
        ["true"] => ok(""),
        ["cat", "/proc/sys/kernel/random/boot_id"] => {
            let tag = match serial {
                "PHONE1234" => "phone-",
                "127.0.0.1:47002" => "second-",
                _ => "",
            };
            ok(format!("boot-{tag}{}\n", dev.get("boot")))
        }
        ["cat", path] => {
            if private(path) && !root {
                return fail(format!("cat: {path}: Permission denied\n"), 1);
            }
            let broken = dev.get("broken");
            if !broken.is_empty() && path.ends_with(&broken) {
                // What a root shell that lost its quoting answers instead of the file.
                return ok(format!("/system/bin/sh: cat '{path}': inaccessible or not found\n"));
            }
            match std::fs::read(dev.file(path)) {
                Ok(bytes) => ok(bytes),
                Err(_) => fail(format!("cat: {path}: No such file or directory\n"), 1),
            }
        }
        ["wc", "-c", "<", path] => {
            if path.ends_with("a;id;.dlc") && (root || !private(path)) {
                return ok("10\n");
            }
            match std::fs::metadata(dev.file(path)) {
                Ok(meta) if root || !private(path) => ok(format!("{}\n", meta.len())),
                _ => fail(format!("/system/bin/sh: can't open {path}\n"), 1),
            }
        }
        ["ls", "-1", dir] => {
            let readable = root || !private(dir);
            match std::fs::read_dir(dev.file(dir)) {
                Ok(entries) if readable => {
                    let mut names: Vec<String> =
                        entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
                    if dir.ends_with("DlContent") {
                        let extra = dev.get("extra_ls");
                        if !extra.is_empty() {
                            names.push(extra);
                        }
                    }
                    names.sort();
                    ok(names.iter().map(|n| format!("{n}\n")).collect::<String>())
                }
                _ => fail(format!("ls: {dir}: No such file or directory\n"), 1),
            }
        }
        ["grep", "-al", needle, paths @ ..] => {
            let mut hits = String::new();
            for pattern in paths {
                let Some(dir) = pattern.strip_suffix("/*") else { continue };
                if private(dir) && !root {
                    continue;
                }
                let Ok(entries) = std::fs::read_dir(dev.file(dir)) else { continue };
                for entry in entries.map(Result::unwrap) {
                    let bytes = std::fs::read(entry.path()).unwrap();
                    if String::from_utf8_lossy(&bytes).contains(needle) {
                        hits += &format!("{dir}/{}\n", entry.file_name().to_string_lossy());
                    }
                }
            }
            if hits.is_empty() { fail("", 1) } else { ok(hits) }
        }
        ["pm", "path", package] => {
            let installed = if is_phone {
                *package == NAVI && dev.get("navi") != "false"
            } else {
                (*package == KSU && dev.get("kernelsu") != "false")
                    || (*package == NAVI && dev.get("navi") != "false")
            };
            if installed { ok(format!("package:/data/app/{package}/base.apk\n")) } else { fail("", 1) }
        }
        ["getprop", "sys.boot_completed"] => ok("1\n"),
        ["monkey", "-p", package, ..] => {
            if dev.get("drop_first_navi_start") == "true" {
                dev.set("drop_first_navi_start", "false");
                dev.log("launch-navi-dropped");
                return ok("");
            }
            dev.log("launch-navi");
            dev.set("front", &format!("{package}/.SplashActivity"));
            ok("")
        }
        ["dumpsys", "activity", "activities"] => {
            let front = match dev.get("front") {
                front if front.is_empty() => "com.android.launcher3/.Launcher".to_string(),
                front => front,
            };
            ok(format!("Display #0\n    topResumedActivity=ActivityRecord{{1 u0 {front} t1}}\n"))
        }
        ["am", "force-stop", KSU] => {
            dev.set("screen", "closed");
            ok("")
        }
        ["am", "start", "-n", activity] if activity.starts_with(KSU) => {
            if dev.get("drop_first_ksu_start") == "true" {
                dev.set("drop_first_ksu_start", "false");
                dev.log("open-kernelsu-dropped");
                return ok("Starting: Intent { cmp=me.weishu.kernelsu/.ui.MainActivity }\n");
            }
            dev.log("open-kernelsu");
            dev.set("screen", "home");
            ok("Starting: Intent { cmp=me.weishu.kernelsu/.ui.MainActivity }\n")
        }
        ["am", "start", "-W", "-a", _, "-d", url] => {
            if dev.get("drop_first_store_start") == "true" {
                dev.set("drop_first_store_start", "false");
                dev.log("open-url-dropped");
            } else {
                dev.log(&format!("open-url {url}"));
                dev.set("front", "com.android.vending/.Store");
            }
            ok("Status: ok\nActivity: com.android.vending/.Store\n")
        }
        ["rm", "-f", path] => {
            let _ = std::fs::remove_file(dev.file(path));
            ok("")
        }
        ["dumpsys", "display"] => ok(b"DisplayViewport{displayId=5, uniqueId='local:77'}".to_vec()),
        ["screencap", "-p", "-d", "77"] => ok(b"\x89PNG fake".to_vec()),
        ["uiautomator", "dump", flags @ .., path] => {
            let xml = screen_xml(dev, flags.contains(&"--windows"));
            let file = dev.file(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, xml).unwrap();
            ok("")
        }
        ["input", rest @ ..] => {
            input(dev, rest);
            ok("")
        }
        _ => not_found(args.first().copied().unwrap_or("")),
    }
}

fn node(package: &str, class: &str, text: &str, checkable: Option<bool>, bounds: (i32, i32, i32, i32)) -> String {
    let (x1, y1, x2, y2) = bounds;
    format!(
        "<node text=\"{text}\" resource-id=\"\" class=\"{class}\" package=\"{package}\" content-desc=\"\" \
         checkable=\"{}\" checked=\"{}\" bounds=\"[{x1},{y1}][{x2},{y2}]\" />",
        checkable.is_some(),
        checkable == Some(true),
    )
}

/// The tabs of a landscape screen sit in a side rail, measured on MuMu at 1280x720.
const RAIL: [(i32, i32, i32, i32); 4] = [(39, 228, 51, 247), (21, 322, 69, 341), (33, 416, 57, 435), (33, 510, 57, 529)];
const BAR: [(i32, i32, i32, i32); 4] =
    [(0, 1180, 180, 1200), (180, 1180, 360, 1200), (360, 1180, 540, 1200), (540, 1180, 720, 1200)];

fn screen_xml(dev: &Device, windows: bool) -> String {
    let rail = dev.get("rail") == "true";
    let text = |label: &str, bounds| node(KSU, "android.widget.TextView", label, None, bounds);
    let tabs = ["홈", "슈퍼유저", "모듈", "설정"]
        .into_iter()
        .zip(if rail { RAIL } else { BAR })
        .map(|(label, bounds)| text(label, bounds))
        .collect::<String>();
    let search = |value: &str| node(KSU, "android.widget.EditText", value, None, (14, 19, 649, 73));
    let screen = dev.get("screen");
    let body = match screen.as_str() {
        // The rail's home page shows nothing but the tabs while it loads.
        "home" if rail => tabs,
        "home" => text("작동 중", (20, 100, 200, 140)) + &tabs,
        "list" => tabs,
        "search" => search(""),
        "results" => search("shell") + &text("com.android.shell", (90, 127, 193, 143)),
        "scrambled" => search("llshe"),
        "profile" => {
            let mut checked = dev.get("ksu") == "on";
            if !checked && dev.get("stale_off_dump") == "true" {
                dev.set("stale_off_dump", "false");
                checked = true;
            }
            text("com.android.shell", (20, 60, 300, 90))
                + &text("슈퍼유저", (20, 250, 200, 280))
                + &node(KSU, "android.view.View", "", Some(checked), (633, 239, 688, 293))
        }
        _ => String::new(),
    };
    let (package, root) = if screen == "closed" || screen.is_empty() {
        ("com.android.launcher3", String::new())
    } else {
        (KSU, body)
    };
    let (width, height) = if rail { (1280, 720) } else { (720, 1280) };
    let tree = node(package, "android.widget.FrameLayout", "", None, (0, 0, width, height)) + &root;
    if windows {
        format!("<?xml version='1.0' ?><displays><display id=\"5\"><window>{tree}</window></display></displays>")
    } else {
        format!("<?xml version='1.0' ?><hierarchy>{tree}</hierarchy>")
    }
}

/// Moves between the screens; any tap or text that misses is logged as `stray`.
fn input(dev: &Device, args: &[&str]) {
    let (display, args) = match args {
        ["-d", display, rest @ ..] => (*display, rest),
        rest => ("", rest),
    };
    let screen = dev.get("screen");
    let inside = |x: &str, y: &str, (x1, y1, x2, y2): (i32, i32, i32, i32)| {
        let (x, y): (i32, i32) = (x.parse().unwrap(), y.parse().unwrap());
        x >= x1 && x <= x2 && y >= y1 && y <= y2
    };
    let rail = dev.get("rail") == "true";
    let tab = if rail { RAIL[1] } else { BAR[1] };
    let field = if rail { (105, 130, 1266, 181) } else { (14, 150, 649, 180) };
    let next = match (screen.as_str(), args) {
        ("home", ["tap", x, y]) if inside(x, y, tab) => Some("list"),
        // A list whose search field never opens swallows every tap.
        ("list", ["tap", ..]) if dev.get("no_field") == "true" => Some("list"),
        ("list", ["tap", x, y]) if inside(x, y, field) => Some("search"),
        ("search", ["text", "shell"]) if dev.get("scramble") == "true" => {
            dev.set("scramble", "false");
            Some("scrambled")
        }
        ("search", ["text", "shell"]) => Some("results"),
        ("scrambled", ["keyevent", "KEYCODE_MOVE_END", del @ ..]) if del == ["KEYCODE_DEL"; 5] => Some("search"),
        ("results", ["tap", x, y]) if inside(x, y, (90, 127, 193, 143)) => Some("profile"),
        ("profile", ["tap", x, y]) if inside(x, y, (633, 239, 688, 293)) => {
            if dev.get("ksu") == "on" {
                if dev.get("ksu_stuck") != "true" {
                    dev.set("ksu", "off");
                    dev.log("ksu off");
                    if dev.get("stale_off_after_tap") == "true" {
                        dev.set("stale_off_after_tap", "false");
                        dev.set("stale_off_dump", "true");
                    }
                }
            } else {
                dev.set("ksu", "on");
                dev.log("ksu on");
            }
            Some("profile")
        }
        _ => None,
    };
    match next {
        Some(next) if display == "5" => dev.set("screen", next),
        _ => dev.log(&format!("stray {screen} {display} {args:?}")),
    }
}

/// adb's quoting of the `exec-out` arguments after the first.
fn escape(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

fn adb(dev: &Device, args: &[String]) -> i32 {
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut serial = "127.0.0.1:47001";
    if args.first() == Some(&"-s") {
        serial = args[1];
        args.drain(..2);
    }
    let out = match args.as_slice() {
        ["devices"] => {
            let mut lines = String::from("List of devices attached\n");
            if !dev.get("phone").is_empty() {
                lines += "PHONE1234\tdevice\n";
            }
            if dev.get("started") == "true" {
                lines += &format!("127.0.0.1:{PORT}\tdevice\n");
            }
            if matches!(dev.get("second_emu").as_str(), "unrooted" | "rooted") {
                lines += "127.0.0.1:47002\tdevice\n";
            }
            ok(lines)
        }
        ["connect" | "disconnect", ..] | ["start-server"] | ["kill-server"] => ok(""),
        ["shell", rest @ ..] => sh(dev, serial, &rest.join(" "), false),
        ["exec-out", first, rest @ ..] => {
            let line = rest.iter().fold(first.to_string(), |line, arg| format!("{line} {}", escape(arg)));
            // exec-out mixes both streams and reports success whatever the command did.
            let mut out = sh(dev, serial, &line, false);
            out.stdout.extend_from_slice(out.stderr.as_bytes());
            ok(out.stdout)
        }
        ["pull", remote, local] => match std::fs::copy(dev.file(remote), local) {
            Ok(_) => ok(""),
            Err(e) => fail(e.to_string(), 1),
        },
        _ => fail(format!("unknown adb command: {args:?}"), 1),
    };
    std::io::stdout().write_all(&out.stdout).unwrap();
    eprint!("{}", out.stderr);
    out.code
}

fn mumu(dev: &Device, args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["info", "-v", "all"] => {
            let started = dev.get("started") == "true";
            let port = if started { format!("\"adb_port\":{PORT},") } else { String::new() };
            let second = if matches!(dev.get("second_emu").as_str(), "unrooted" | "rooted") {
                ",\"1\":{\"index\":\"1\",\"name\":\"Second MuMu\",\"adb_port\":47002,\"is_android_started\":true}"
            } else {
                ""
            };
            println!("{{\"0\":{{\"index\":\"0\",\"name\":\"Fake MuMu\",{port}\"is_android_started\":{started}}}{second}}}");
        }
        ["setting", "-v", "0" | "1", "-k", "root_permission"] => {
            println!("{{\"root_permission\":\"{}\"}}", dev.get("mumu_root"));
        }
        ["setting", "-v", "0", "-k", "root_permission", "-val", value] => {
            dev.log(&format!("mumu root {value}"));
            dev.set("mumu_root", value);
        }
        ["control", "-v", "0", action @ ("launch" | "restart")] => {
            if dev.get("mumu_503") == *action {
                dev.set("mumu_503", "");
                dev.log(&format!("mumu {action} -503"));
                println!("{{\"errcode\": -503, \"errmsg\": \"mainnx connect failed\"}}");
                return -503;
            }
            if dev.get("mumu_err") == *action {
                dev.log(&format!("mumu {action} err"));
                println!("{{\"errcode\": -500, \"errmsg\": \"boom\"}}");
                return -500;
            }
            dev.log(&format!("mumu {action}"));
            dev.set("started", "true");
            dev.reboot();
        }
        _ => {
            eprintln!("unknown MuMuManager command: {args:?}");
            return 1;
        }
    }
    0
}

fn main() {
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_stem().unwrap().to_string_lossy().to_ascii_lowercase();
    let dev = Device { state: exe.parent().and_then(Path::parent).unwrap().join("state") };
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(if name == "mumumanager" { mumu(&dev, &args) } else { adb(&dev, &args) });
}
