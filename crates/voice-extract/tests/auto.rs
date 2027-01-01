//! The one-button flow against a fake `adb.exe` and `MuMuManager.exe` (`support/fake_device.rs`).

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{synthetic_dlc, synthetic_mp3, write_zip_bytes};
use pqpnavi_voice_extract::auto::{AutoCallbacks, AutoError, AutoOptions, AutoSummary, run_auto};
use pqpnavi_voice_extract::output::{installed_mod_dirs, parse_steam_library_paths};
use pqpnavi_voice_extract::strings;
use tempfile::{TempDir, tempdir};

const DLC_DIR: &str = "fs/data/user/0/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent";
const CACHE_DIR: &str = "fs/data/user/0/com.locnall.KimGiSa/cache/WebView/Default/HTTP Cache/Cache_Data";
const VOICES: [(&str, &str); 2] = [("20131203-00010", "하나 누나"), ("20200101-00020", "두나 오빠")];

fn fake_binary() -> &'static Path {
    static FAKE: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    &FAKE
        .get_or_init(|| {
            let dir = tempdir().unwrap();
            let source = dir.path().join("fake_device.rs");
            std::fs::write(&source, include_str!("support/fake_device.rs")).unwrap();
            let exe = dir.path().join("fake_device.exe");
            let status =
                Command::new("rustc").args(["--edition", "2024"]).arg(&source).arg("-o").arg(&exe).status().unwrap();
            assert!(status.success(), "failed to compile the fake device");
            (dir, exe)
        })
        .1
}

struct Fake {
    dir: TempDir,
}

impl Fake {
    /// A started MuMu with KakaoNavi, KernelSU, MuMu root on, Shell not allowed and two voices.
    fn new() -> Self {
        let fake = Self { dir: tempdir().unwrap() };
        let root = fake.dir.path();
        std::fs::create_dir_all(root.join("nx_main")).unwrap();
        std::fs::copy(fake_binary(), root.join("nx_main/adb.exe")).unwrap();
        std::fs::copy(fake_binary(), root.join("nx_main/MuMuManager.exe")).unwrap();
        std::fs::create_dir_all(root.join("state").join(CACHE_DIR)).unwrap();
        std::fs::create_dir_all(root.join("state").join(DLC_DIR)).unwrap();
        for (key, value) in [("started", "true"), ("mumu_root", "true"), ("ksu", "off"), ("boot", "1"), ("log", "")] {
            fake.set(key, value);
        }
        for (index, (id, name)) in VOICES.iter().enumerate() {
            fake.add_voice(id, index as u8 + 1);
            let entry = format!(
                r#"{{"id":"{id}","name":"{name}","dlc_type":"navigation_voice","url":"https://example.invalid/{id}"}}"#
            );
            std::fs::write(root.join("state").join(CACHE_DIR).join(format!("f_{index:04}")), entry).unwrap();
        }
        let apk_dir = root.join("state/fs/data/app/com.locnall.KimGiSa");
        std::fs::create_dir_all(&apk_dir).unwrap();
        let apk = write_zip_bytes(&[
            ("res/raw/snd_0.mp3", synthetic_mp3(20)),
            ("res/raw/snd_3.mp3", synthetic_mp3(23)),
            ("res/raw/snd_5.mp3", synthetic_mp3(25)),
        ]);
        std::fs::write(apk_dir.join("base.apk"), apk).unwrap();
        fake
    }

    fn set(&self, key: &str, value: &str) {
        std::fs::write(self.dir.path().join("state").join(key), value).unwrap();
    }

    fn get(&self, key: &str) -> String {
        std::fs::read_to_string(self.dir.path().join("state").join(key)).unwrap_or_default().trim().to_string()
    }

    fn add_voice(&self, id: &str, seed: u8) {
        let dlc = synthetic_dlc(&[(300, synthetic_mp3(seed)), (301, synthetic_mp3(seed + 1))]);
        std::fs::write(self.dir.path().join("state").join(DLC_DIR).join(format!("{id}.dlc")), dlc).unwrap();
    }

    fn device_voice(&self, id: &str) -> Vec<u8> {
        std::fs::read(self.dir.path().join("state").join(DLC_DIR).join(format!("{id}.dlc"))).unwrap()
    }

    fn adb(&self) -> PathBuf {
        self.dir.path().join("nx_main/adb.exe")
    }

    fn output(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    fn written_voice(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.output().join("voices").join(format!("{id}.dlc"))).ok()
    }

    fn options(&self) -> AutoOptions {
        AutoOptions {
            adb_override: Some(self.adb()),
            explicit_output: Some(self.output()),
            log_dir: self.dir.path().join("logs"),
            install_roots: Some(vec![self.dir.path().to_path_buf()]),
            download_wait: Duration::from_secs(20),
            boot_wait: Duration::from_secs(20),
            poll: Duration::from_millis(50),
            ..AutoOptions::default()
        }
    }

    fn run(&self, ui: &mut Ui) -> Result<AutoSummary, AutoError> {
        let cancel = ui.cancel.clone();
        let result = run_auto(&self.options(), cancel.as_ref(), ui);
        assert!(!self.get("log").contains("stray"), "a tap missed its page:\n{}", self.get("log"));
        result
    }
}

type StatusHook<'a> = Box<dyn FnMut(&str) + 'a>;

/// Answers the questions and records what the user was shown.
struct Ui<'a> {
    yes: bool,
    statuses: Vec<String>,
    questions: Vec<String>,
    cancel: std::sync::Arc<AtomicBool>,
    cancel_at: Option<&'static str>,
    on_status: Option<StatusHook<'a>>,
}

impl Ui<'_> {
    fn answering(yes: bool) -> Self {
        Self {
            yes,
            statuses: Vec::new(),
            questions: Vec::new(),
            cancel: Default::default(),
            cancel_at: None,
            on_status: None,
        }
    }
}

impl AutoCallbacks for Ui<'_> {
    fn on_status(&mut self, message: &str) {
        self.statuses.push(message.to_string());
        if self.cancel_at == Some(message) {
            self.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(hook) = self.on_status.as_mut() {
            hook(message);
        }
    }

    fn confirm_start_mumu(&mut self, question: &str) -> bool {
        self.questions.push(question.to_string());
        self.yes
    }

    fn confirm_enable_root(&mut self, question: &str) -> bool {
        self.questions.push(question.to_string());
        self.yes
    }
}

#[test]
fn the_fake_answers_the_old_root_read_with_error_text_like_the_real_device() {
    let fake = Fake::new();
    fake.set("ksu", "on");
    let id = VOICES[0].0;
    let path = format!("/data/user/0/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent/{id}.dlc");
    let read = |args: &[&str]| Command::new(fake.adb()).args(["-s", "x", "exec-out"]).args(args).output().unwrap();

    let old = read(&["su", "-c", &format!("'cat '\\''{path}'\\'''")]);
    assert!(old.status.success());
    let text = String::from_utf8_lossy(&old.stdout);
    assert!(text.starts_with("/system/bin/sh: cat '/data"), "{text}");

    let fixed = read(&[&format!("su -c 'cat {path}'")]);
    assert_eq!(fixed.stdout, fake.device_voice(id));
}

#[test]
fn one_run_reads_voices_names_and_effects_and_switches_root_off_again() {
    let fake = Fake::new();
    let mut ui = Ui::answering(true);
    let summary = fake.run(&mut ui).unwrap();

    assert_eq!(ui.questions, [strings::AUTO_PROMPT_KERNELSU]);
    assert_eq!((summary.voices, summary.named, summary.written, summary.effects), (2, 2, 2, 3));
    assert!(!summary.cancelled && !summary.incomplete);
    assert!(summary.restore_failed.is_empty(), "{:?}", summary.restore_failed);
    assert!(summary.notices.contains(&strings::internal_pulled(2)), "{:?}", summary.notices);
    for (id, _) in VOICES {
        assert_eq!(fake.written_voice(id), Some(fake.device_voice(id)), "{id}");
    }
    let names = std::fs::read_to_string(fake.output().join("voices/voices.tsv")).unwrap();
    for (id, name) in VOICES {
        assert!(names.contains(&format!("{id}\t{name}")), "{names}");
    }
    assert!(!names.contains("example.invalid"));
    assert_eq!(fake.get("ksu"), "off");
    let log = fake.get("log");
    assert!(log.contains("ksu on") && log.contains("ksu off"), "{log}");
    assert!(!log.contains("mumu"), "{log}");
}

#[test]
fn a_side_rail_in_landscape_is_not_taken_for_content() {
    let fake = Fake::new();
    fake.set("rail", "true");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(fake.get("ksu"), "off");
    assert!(!fake.dir.path().join("logs").exists());
}

#[test]
fn a_lost_first_kernelsu_start_is_retried() {
    let fake = Fake::new();
    fake.set("rail", "true");
    fake.set("drop_first_ksu_start", "true");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(fake.get("ksu"), "off");
    let log = fake.get("log");
    assert!(log.contains("open-kernelsu-dropped"), "{log}");
    assert!(log.contains("open-kernelsu\n"), "{log}");
}

#[test]
fn a_failed_screen_walk_leaves_what_the_screen_showed() {
    let fake = Fake::new();
    fake.set("rail", "true");
    fake.set("no_field", "true");
    let err = fake.run(&mut Ui::answering(true)).unwrap_err();

    assert!(err.message.starts_with(strings::KERNELSU_SWITCH_NOT_FOUND), "{}", err.message);
    let logs: Vec<PathBuf> =
        std::fs::read_dir(fake.dir.path().join("logs")).unwrap().map(|e| e.unwrap().path()).collect();
    let trace = logs.iter().find(|p| p.extension().is_some_and(|e| e == "txt")).unwrap();
    assert!(err.message.contains(&trace.display().to_string()), "{}", err.message);
    let trace = std::fs::read_to_string(trace).unwrap();
    assert!(trace.contains("TabBarOnly") && trace.contains("슈퍼유저"), "{trace}");
    assert!(logs.iter().any(|p| p.extension().is_some_and(|e| e == "png")), "{logs:?}");
}

#[test]
fn a_scrambled_search_is_cleared_and_typed_again() {
    let fake = Fake::new();
    fake.set("scramble", "true");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(fake.get("scramble"), "false");
    assert!(summary.restore_failed.is_empty(), "{:?}", summary.restore_failed);
    assert_eq!(fake.get("ksu"), "off");
}

#[test]
fn a_downloaded_voice_wins_over_the_one_in_the_apk() {
    let fake = Fake::new();
    let apk = write_zip_bytes(&[("res/raw/default_snd.dlc", synthetic_dlc(&[(300, synthetic_mp3(90))]))]);
    std::fs::write(fake.dir.path().join("state/fs/data/app/com.locnall.KimGiSa/base.apk"), apk).unwrap();
    fake.add_voice("snd_default_woman_kor", 30);
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 3);
    assert_eq!(fake.written_voice("snd_default_woman_kor"), Some(fake.device_voice("snd_default_woman_kor")));
}

#[test]
fn a_voice_that_cannot_be_read_whole_is_not_written_and_is_counted() {
    let fake = Fake::new();
    let (broken, fine) = (VOICES[0].0, VOICES[1].0);
    fake.set("broken", &format!("{broken}.dlc"));
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert!(summary.incomplete);
    assert_eq!((summary.voices, summary.written), (1, 1));
    assert!(summary.notices.contains(&strings::internal_pulled(1)), "{:?}", summary.notices);
    assert!(summary.notices.contains(&strings::internal_failed(1)), "{:?}", summary.notices);
    assert_eq!(fake.written_voice(broken), None);
    assert_eq!(fake.written_voice(fine), Some(fake.device_voice(fine)));
}

#[test]
fn a_cancel_while_reading_switches_the_permission_off_again() {
    for status in [strings::AUTO_ENABLING_ROOT, strings::AUTO_READING_VOICES] {
        let fake = Fake::new();
        let mut ui = Ui::answering(true);
        ui.cancel_at = Some(status);
        let summary = fake.run(&mut ui).unwrap();

        assert!(summary.cancelled, "{status}");
        assert!(summary.restore_failed.is_empty(), "{status}: {:?}", summary.restore_failed);
        assert_eq!(fake.get("ksu"), "off", "{status}");
        assert!(!fake.output().exists(), "{status}");
    }
}

#[test]
fn a_permission_that_was_already_on_is_used_and_left_on() {
    let fake = Fake::new();
    fake.set("ksu", "on");
    let mut ui = Ui::answering(false);
    let summary = fake.run(&mut ui).unwrap();

    assert!(ui.questions.is_empty());
    assert_eq!(summary.written, 2);
    assert_eq!(fake.get("ksu"), "on");
    assert!(!fake.get("log").contains("kernelsu"));
}

#[test]
fn declining_changes_nothing() {
    let fake = Fake::new();
    let summary = fake.run(&mut Ui::answering(false)).unwrap();

    assert!(summary.cancelled);
    assert_eq!(fake.get("ksu"), "off");
    assert_eq!(fake.get("log"), "");
    assert!(!fake.output().exists());
}

#[test]
fn mumu_root_is_switched_on_with_a_restart_and_back_off() {
    let fake = Fake::new();
    fake.set("mumu_root", "false");
    let mut ui = Ui::answering(true);
    let summary = fake.run(&mut ui).unwrap();

    assert_eq!(ui.questions, [strings::AUTO_PROMPT_MUMU_AND_KERNELSU]);
    assert_eq!(summary.written, 2);
    assert!(summary.restore_failed.is_empty(), "{:?}", summary.restore_failed);
    assert!(summary.notices.contains(&strings::RESTORE_MUMU_NEXT_BOOT.to_string()));
    assert_eq!((fake.get("mumu_root").as_str(), fake.get("ksu").as_str()), ("false", "off"));
    let log = fake.get("log");
    let at = |line: &str| log.find(line).unwrap_or_else(|| panic!("{line} missing:\n{log}"));
    assert!(at("mumu root true") < at("mumu restart"));
    assert!(at("mumu restart") < at("ksu on"));
    assert!(at("ksu on") < at("ksu off"));
    assert!(at("ksu off") < at("mumu root false"));
}

#[test]
fn a_stopped_mumu_is_started_after_asking() {
    let fake = Fake::new();
    fake.set("started", "false");
    let mut ui = Ui::answering(true);
    let summary = fake.run(&mut ui).unwrap();

    assert_eq!(ui.questions, [strings::confirm_start_mumu("Fake MuMu"), strings::AUTO_PROMPT_KERNELSU.to_string()]);
    assert_eq!(summary.written, 2);
    assert!(fake.get("log").contains("mumu launch"));
}

#[test]
fn a_permission_that_will_not_switch_off_is_reported() {
    let fake = Fake::new();
    fake.set("ksu_stuck", "true");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(summary.restore_failed, [strings::RESTORE_KERNELSU_FAILED]);
}

#[test]
fn waits_for_a_voice_to_be_downloaded_in_the_app() {
    let fake = Fake::new();
    for (id, _) in VOICES {
        std::fs::remove_file(fake.dir.path().join("state").join(DLC_DIR).join(format!("{id}.dlc"))).unwrap();
    }
    let mut ui = Ui::answering(true);
    ui.on_status = Some(Box::new(|message| {
        if message == strings::AUTO_WAITING_DOWNLOAD {
            fake.add_voice(VOICES[0].0, 7);
        }
    }));
    let summary = fake.run(&mut ui).unwrap();

    assert!(ui.statuses.contains(&strings::AUTO_WAITING_DOWNLOAD.to_string()));
    assert_eq!(summary.written, 1);
    assert!(fake.get("log").contains("launch-navi"));
    assert_eq!(fake.get("ksu"), "off");
}

#[test]
fn a_missing_kakaonavi_opens_its_store_page() {
    let fake = Fake::new();
    fake.set("navi", "false");
    let error = fake.run(&mut Ui::answering(true)).unwrap_err();

    assert_eq!(error.message, strings::AUTO_KAKAONAVI_MISSING);
    assert!(fake.get("log").contains("open-url market://details?id=com.locnall.KimGiSa"));
}

#[test]
fn a_lost_store_start_is_made_again() {
    let fake = Fake::new();
    fake.set("navi", "false");
    fake.set("drop_first_store_start", "true");
    let error = fake.run(&mut Ui::answering(true)).unwrap_err();

    assert_eq!(error.message, strings::AUTO_KAKAONAVI_MISSING);
    let log = fake.get("log");
    assert!(log.contains("open-url-dropped") && log.contains("open-url market://"), "{log}");
}

#[test]
fn a_lost_kakaonavi_start_is_made_again() {
    let fake = Fake::new();
    for (id, _) in VOICES {
        std::fs::remove_file(fake.dir.path().join("state").join(DLC_DIR).join(format!("{id}.dlc"))).unwrap();
    }
    fake.set("drop_first_navi_start", "true");
    // Nobody downloads a voice, so the wait runs out.
    let mut options = fake.options();
    options.download_wait = Duration::from_secs(3);
    let mut ui = Ui::answering(true);
    let cancel = ui.cancel.clone();
    let _ = run_auto(&options, cancel.as_ref(), &mut ui);

    let log = fake.get("log");
    assert!(log.contains("launch-navi-dropped"), "{log}");
    assert_eq!(log.matches("launch-navi\n").count(), 1, "{log}");
    let trace = std::fs::read_dir(fake.dir.path().join("logs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "txt"))
        .unwrap();
    let trace = std::fs::read_to_string(trace).unwrap();
    assert!(trace.contains("start #1") && trace.contains("start #2") && !trace.contains("start #3"), "{trace}");
}

#[test]
fn finds_mod_folders_only_where_the_mod_is_installed() {
    let tmp = tempdir().unwrap();
    let touch = |path: &str| {
        let path = tmp.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    };
    touch("iv/GTAIV.exe");
    touch("iv/plugins/PqpNavi.asi");
    touch("six/game_scarlett_master.exe");
    touch("six/PqpNavi6.dll");
    touch("bare/GTAIV.exe");
    let candidates: Vec<PathBuf> =
        ["iv", "six", "bare", "iv/plugins", "missing"].iter().map(|d| tmp.path().join(d)).collect();

    assert_eq!(
        installed_mod_dirs(&candidates),
        [tmp.path().join("iv/plugins").join("PqpNavi"), tmp.path().join("six").join("PqpNavi")]
    );

    let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Steam\"\n\t}\n}\n";
    assert_eq!(parse_steam_library_paths(vdf), [PathBuf::from(r"C:\Steam")]);
}

#[test]
fn a_shell_unsafe_voice_filename_is_refused_and_counted_as_failed() {
    let fake = Fake::new();
    fake.set("extra_ls", "a;id;.dlc");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert!(summary.incomplete);
    assert_eq!(summary.written, 2);
    assert!(summary.notices.contains(&strings::internal_failed(1)), "{:?}", summary.notices);
    assert!(!fake.get("log").contains("injected"), "{}", fake.get("log"));
}

#[test]
fn unrooted_phone_offers_stopped_mumu_while_rooted_phone_is_used_directly() {
    let fake = Fake::new();
    fake.set("started", "false");
    fake.set("phone", "unrooted");
    let mut ui = Ui::answering(true);
    let summary = fake.run(&mut ui).unwrap();
    assert_eq!(ui.questions, [strings::confirm_start_mumu("Fake MuMu"), strings::AUTO_PROMPT_KERNELSU.to_string()]);
    assert_eq!(summary.written, 2);
    assert!(fake.get("log").contains("mumu launch"));

    let rooted = Fake::new();
    rooted.set("started", "false");
    rooted.set("phone", "rooted");
    let mut ui = Ui::answering(false);
    let summary = rooted.run(&mut ui).unwrap();
    assert!(ui.questions.is_empty(), "{:?}", ui.questions);
    assert_eq!(summary.written, 2);
    assert!(!rooted.get("log").contains("mumu"));
}

#[test]
fn multiple_emulators_prefer_rooted_else_name_the_emulator_in_the_prompt() {
    let fake = Fake::new();
    fake.set("second_emu", "rooted");
    let mut ui = Ui::answering(false);
    let summary = fake.run(&mut ui).unwrap();
    assert!(ui.questions.is_empty(), "{:?}", ui.questions);
    assert_eq!(summary.written, 2);

    let unrooted = Fake::new();
    unrooted.set("second_emu", "unrooted");
    let mut ui = Ui::answering(true);
    let summary = unrooted.run(&mut ui).unwrap();
    let expected = format!("{}\n{}", strings::AUTO_PROMPT_KERNELSU, strings::auto_prompt_target("Fake MuMu"));
    assert_eq!(ui.questions, [expected]);
    assert_eq!(summary.written, 2);
}

#[test]
fn restore_opens_kernelsu_and_switches_off_even_when_su_reports_false() {
    let fake = Fake::new();
    fake.set("su_lies_off", "true");
    let err = fake.run(&mut Ui::answering(true)).unwrap_err();

    assert_eq!(fake.get("ksu"), "off");
    assert!(err.restore_failed.is_empty(), "{:?}", err.restore_failed);
    let log = fake.get("log");
    assert!(log.contains("ksu on") && log.contains("ksu off"), "{log}");

    let stuck = Fake::new();
    stuck.set("su_lies_off", "true");
    stuck.set("ksu_stuck", "true");
    let err = stuck.run(&mut Ui::answering(true)).unwrap_err();
    assert_eq!(stuck.get("ksu"), "on");
    assert_eq!(err.restore_failed, [strings::RESTORE_KERNELSU_FAILED]);
}

#[test]
fn restore_waits_for_a_stale_ui_dump_without_tapping_twice() {
    let fake = Fake::new();
    fake.set("stale_off_after_tap", "true");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert!(summary.restore_failed.is_empty(), "{:?}", summary.restore_failed);
    assert_eq!(fake.get("ksu"), "off");
    assert_eq!(fake.get("stale_off_dump"), "false");
    let log = fake.get("log");
    assert_eq!(log.matches("ksu off").count(), 1, "{log}");
    assert_eq!(log.matches("ksu on").count(), 1, "{log}");
}

#[test]
fn cold_start_retries_mainnx_connect_503_on_launch() {
    let fake = Fake::new();
    fake.set("started", "false");
    fake.set("mumu_503", "launch");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    let log = fake.get("log");
    let first = log.find("mumu launch -503").unwrap_or_else(|| panic!("missing -503:\n{log}"));
    let second = log.find("mumu launch\n").unwrap_or_else(|| panic!("missing retry launch:\n{log}"));
    assert!(first < second, "{log}");
}

#[test]
fn restart_retries_mainnx_connect_503_when_enabling_mumu_root() {
    let fake = Fake::new();
    fake.set("mumu_root", "false");
    fake.set("mumu_503", "restart");
    let summary = fake.run(&mut Ui::answering(true)).unwrap();

    assert_eq!(summary.written, 2);
    assert_eq!(fake.get("mumu_root"), "false");
    let log = fake.get("log");
    let first = log.find("mumu restart -503").unwrap_or_else(|| panic!("missing restart -503:\n{log}"));
    let second = log.find("mumu restart\n").unwrap_or_else(|| panic!("missing retry restart:\n{log}"));
    assert!(first < second, "{log}");
}

#[test]
fn mumu_control_other_error_stops_immediately_with_errcode_and_errmsg() {
    let fake = Fake::new();
    fake.set("started", "false");
    fake.set("mumu_err", "launch");
    let err = fake.run(&mut Ui::answering(true)).unwrap_err();

    assert!(err.message.contains("-500"), "{}", err.message);
    assert!(err.message.contains("boom"), "{}", err.message);
    let log = fake.get("log");
    assert_eq!(log.matches("mumu launch err").count(), 1, "{log}");
}
