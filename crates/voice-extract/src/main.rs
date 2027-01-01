#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Windows GUI tool (with silent CLI switches for automation) for extracting KakaoNavi voices.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use clap::Parser;
use pqpnavi_voice_extract::adb::{
    DeviceFilter, discover_emulator_ports, discover_emulator_roots, find_adb, pull_from_device,
};
use pqpnavi_voice_extract::archive::{ExtractedBundle, collect_from_paths};
use pqpnavi_voice_extract::auto::{AutoCallbacks, AutoOptions, run_auto};
use pqpnavi_voice_extract::gui::{DemoState, GuiLaunchOptions, run_gui};
use pqpnavi_voice_extract::output::{WriteStatus, detect_mod_dir};
use pqpnavi_voice_extract::{ExtractReport, strings, write_bundle};

#[derive(Parser, Debug)]
#[command(
    name = "pqpnavi-voice-extract",
    about = "본인 기기·에뮬레이터·앱 파일에서 카카오내비 목소리와 효과음을 PqpNavi 폴더로 가져옵니다.",
    long_about = "본인이 카카오내비 앱에서 받은 목소리(.dlc)와 앱 파일의 기본 목소리·효과음을\n\
                  확인한 뒤 PqpNavi/voices/ 폴더에 저장합니다.\n\
                  카카오 서버에 접속하지 않으며, 로그인·루팅·앱 변조를 하지 않습니다."
)]
struct Cli {
    /// 추출할 .apk, .apkm, .xapk 파일 또는 내려받은 .dlc 폴더 경로 (여러 개 지정 가능)
    #[arg(value_name = "INPUT")]
    inputs: Vec<PathBuf>,

    /// USB 디버깅이 허용된 안드로이드 휴대폰에서 내려받은 음성과 설치된 앱 APK를 가져옵니다.
    #[arg(long)]
    phone: bool,

    /// 실행 중인 PC 안드로이드 에뮬레이터(MuMu·LDPlayer·BlueStacks 등)의 로컬 adb 포트로 연결해 가져옵니다.
    #[arg(long)]
    emulator: bool,

    /// 연결할 adb 주소 (예: 127.0.0.1:7555). 여러 개 지정 가능.
    #[arg(long, value_name = "HOST:PORT")]
    connect: Vec<String>,

    /// 사용할 adb 실행 파일 경로 (생략하면 PATH·SDK·에뮬레이터 설치 경로에서 찾습니다.)
    #[arg(long, value_name = "PATH")]
    adb: Option<PathBuf>,

    /// 저장할 기준 폴더 (`<폴더>/voices/` 아래에 저장됩니다.)
    #[arg(short, long, value_name = "DIR")]
    output: Option<PathBuf>,

    /// 이미 존재하는 음성·효과음·voices.tsv 항목을 덮어씁니다.
    #[arg(long)]
    overwrite: bool,

    /// 명령줄 모드로 강제 실행합니다 (창을 열지 않음).
    #[arg(long)]
    cli: bool,

    /// 창의 '목소리 자동으로 가져오기'와 같은 일을 창 없이 합니다.
    #[arg(long)]
    auto: bool,

    /// --auto에서 에뮬레이터 실행·루트 권한 허용을 묻지 않고 진행합니다.
    #[arg(long, requires = "auto")]
    yes: bool,

    /// (검증용) 시뮬레이션 상태로 창을 엽니다: found, running, done, unauthorized, idle, auto-running,
    /// question, auto-done, auto-error
    #[arg(long, hide = true)]
    demo_state: Option<String>,

    /// (검증용) 창 화면을 지정한 PNG 경로에 저장한 뒤 종료합니다.
    #[arg(long, hide = true)]
    screenshot: Option<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if cli.auto {
        return auto(cli);
    }
    let cli_mode = cli.cli
        || cli.phone
        || cli.emulator
        || !cli.connect.is_empty()
        || (!cli.inputs.is_empty() && cli.demo_state.is_none() && cli.screenshot.is_none());
    if !cli_mode {
        let demo_state = cli.demo_state.as_deref().and_then(|s| match s.to_ascii_lowercase().as_str() {
            "found" => Some(DemoState::Found),
            "running" => Some(DemoState::Running),
            "done" => Some(DemoState::Done),
            "unauthorized" => Some(DemoState::Unauthorized),
            "idle" => Some(DemoState::Idle),
            "auto-running" => Some(DemoState::AutoRunning),
            "question" => Some(DemoState::Question),
            "auto-done" => Some(DemoState::AutoDone),
            "auto-error" => Some(DemoState::AutoError),
            _ => None,
        });
        let opts = GuiLaunchOptions {
            search_roots: default_search_roots(),
            initial_inputs: cli.inputs,
            initial_target: cli.output,
            demo_state,
            screenshot_path: cli.screenshot,
        };
        return match run_gui(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let _ = rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title(strings::WINDOW_TITLE)
                    .set_description(err)
                    .show();
                ExitCode::FAILURE
            }
        };
    }

    let result = run(cli);
    if let Err(err) = &result {
        eprintln!("오류: {err}");
    }
    if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Progress goes to stdout line by line. The answer to every question is `--yes`.
struct ConsoleCallbacks {
    yes: bool,
}

impl ConsoleCallbacks {
    fn ask(&self, question: &str) -> bool {
        println!("{question}");
        if !self.yes {
            println!("{}", strings::AUTO_NEEDS_YES);
        }
        self.yes
    }
}

impl AutoCallbacks for ConsoleCallbacks {
    fn on_status(&mut self, message: &str) {
        println!("{message}");
    }

    fn confirm_start_mumu(&mut self, question: &str) -> bool {
        self.ask(question)
    }

    fn confirm_enable_root(&mut self, question: &str) -> bool {
        self.ask(question)
    }
}

/// Exit codes: 0 all voices written, 1 error or downloaded voices left out, 2 cancelled or not
/// allowed, 3 a permission the tool switched on could not be switched off.
fn auto(cli: Cli) -> ExitCode {
    if !cli.inputs.is_empty() || cli.phone || cli.emulator {
        eprintln!("오류: {}", strings::CLI_AUTO_NEEDS_NO_INPUT);
        return ExitCode::FAILURE;
    }
    let options = AutoOptions {
        adb_override: cli.adb,
        connect_addrs: cli.connect,
        search_roots: default_search_roots(),
        explicit_output: cli.output,
        overwrite: cli.overwrite,
        ..AutoOptions::default()
    };
    let (notices, restore_failed, code) =
        match run_auto(&options, &AtomicBool::new(false), &mut ConsoleCallbacks { yes: cli.yes }) {
            Ok(summary) if summary.cancelled => {
                println!("{}", strings::AUTO_CANCELLED);
                (summary.notices, summary.restore_failed, 2)
            }
            Ok(summary) => {
                println!("{}", strings::auto_voice_total(summary.voices, summary.named));
                println!(
                    "{}",
                    strings::auto_done_summary(
                        summary.written,
                        summary.overwritten,
                        summary.skipped,
                        summary.effects,
                        summary.targets.len(),
                    )
                );
                for target in &summary.targets {
                    println!("{}", strings::result_folder(&target.join("voices").to_string_lossy()));
                }
                if summary.incomplete {
                    println!("{}", strings::AUTO_INCOMPLETE_TITLE);
                }
                (summary.notices, summary.restore_failed, u8::from(summary.incomplete))
            }
            Err(error) => {
                eprintln!("오류: {}", error.message);
                (error.notices, error.restore_failed, 1)
            }
        };
    for note in &notices {
        println!("안내: {note}");
    }
    for line in &restore_failed {
        eprintln!("{line}");
    }
    ExitCode::from(if restore_failed.is_empty() { code } else { 3 })
}

fn run(cli: Cli) -> Result<(), String> {
    let search_roots = default_search_roots();
    let use_phone = cli.phone || cli.emulator || !cli.connect.is_empty();
    let mut connect_addrs = cli.connect;
    if cli.emulator {
        for port in discover_emulator_ports(&discover_emulator_roots()) {
            if !connect_addrs.iter().any(|a| a == &port) {
                connect_addrs.push(port);
            }
        }
    }
    let mut input_paths = cli.inputs;

    if input_paths.is_empty() && !use_phone {
        return Err("입력 파일/폴더 경로 또는 --phone / --emulator 옵션을 지정해 주세요.".into());
    }

    let target_dir = match cli.output {
        Some(dir) => dir,
        None => match detect_mod_dir(&search_roots) {
            Some(dir) => {
                println!("자동으로 PqpNavi 폴더를 찾았습니다: {}", dir.display());
                dir
            }
            None => PathBuf::from("PqpNavi"),
        },
    };

    let mut notices = Vec::new();
    let mut voice_names = BTreeMap::new();
    let _staging_guard = if use_phone {
        let adb_path = find_adb(cli.adb.as_deref()).ok_or_else(|| {
            "adb 실행 파일을 찾지 못했습니다. Android Platform-Tools를 설치하고 PATH에 추가하거나 --adb 옵션으로 경로를 지정해 주세요."
                .to_string()
        })?;
        println!("adb 경로: {}", adb_path.display());
        let staging = tempfile::Builder::new()
            .prefix("pqpnavi-voice-extract-")
            .tempdir()
            .map_err(|e| format!("임시 폴더를 만들지 못했습니다: {e}"))?;
        let filter = if cli.phone && !cli.emulator {
            DeviceFilter::PhoneOnly
        } else if cli.emulator && !cli.phone {
            DeviceFilter::EmulatorOnly
        } else {
            DeviceFilter::Any
        };
        println!("기기나 에뮬레이터에서 카카오내비 목소리와 앱 파일을 가져오는 중...");
        let pulled = pull_from_device(&adb_path, staging.path(), &connect_addrs, None, filter)?;
        println!("사용한 기기: {}", pulled.serial);
        input_paths.extend(pulled.inputs());
        voice_names = pulled.voice_names;
        notices = pulled.notices;
        Some(staging)
    } else {
        None
    };

    let mut bundle = collect_from_paths(&input_paths)?;
    drop(_staging_guard);
    bundle.names.extend(voice_names);

    if bundle.voices.is_empty() && bundle.effects.is_empty() {
        for line in &bundle.skipped {
            println!("건너뜀: {line}");
        }
        for note in &notices {
            println!("안내: {note}");
        }
        return Err("가져올 수 있는 목소리(.dlc)나 효과음(snd_0/3/5.mp3)을 찾지 못했습니다.".into());
    }

    let report = write_bundle(&bundle, &target_dir, cli.overwrite)?;
    print_report(&target_dir, &bundle, &report, &notices);
    Ok(())
}

fn print_report(target_dir: &Path, bundle: &ExtractedBundle, report: &ExtractReport, notices: &[String]) {
    let fmt_list = |ids: &[String]| ids.iter().map(|id| bundle.display_label(id)).collect::<Vec<_>>().join(", ");
    println!("저장 위치: {}", target_dir.join("voices").display());
    if !report.written_voices.is_empty() {
        println!("목소리 저장 ({}): {}", report.written_voices.len(), fmt_list(&report.written_voices));
    }
    if !report.overwritten_voices.is_empty() {
        println!("목소리 덮어쓰기 ({}): {}", report.overwritten_voices.len(), fmt_list(&report.overwritten_voices));
    }
    if !report.skipped_existing_voices.is_empty() {
        println!(
            "목소리 그대로 둠 ({}, --overwrite로 덮어쓰기 가능): {}",
            report.skipped_existing_voices.len(),
            fmt_list(&report.skipped_existing_voices)
        );
    }
    if !report.written_effects.is_empty() {
        println!("효과음 저장 ({}): {}", report.written_effects.len(), report.written_effects.join(", "));
    }
    if !report.overwritten_effects.is_empty() {
        println!("효과음 덮어쓰기 ({}): {}", report.overwritten_effects.len(), report.overwritten_effects.join(", "));
    }
    if !report.skipped_existing_effects.is_empty() {
        println!(
            "효과음 그대로 둠 ({}, --overwrite로 덮어쓰기 가능): {}",
            report.skipped_existing_effects.len(),
            report.skipped_existing_effects.join(", ")
        );
    }
    match report.tsv_status {
        Some(WriteStatus::Written) => println!("표시 이름 목록: voices.tsv 생성됨"),
        Some(WriteStatus::Overwritten) => println!("표시 이름 목록: voices.tsv 갱신됨"),
        Some(WriteStatus::SkippedExisting) | None => {}
    }
    let missing = bundle.missing_from_catalog();
    if !missing.is_empty() {
        let list = missing.iter().map(|(id, name)| format!("{name} ({id})")).collect::<Vec<_>>().join(", ");
        println!("앱에서 아직 안 받은 목소리 ({}): {list}", missing.len());
        println!("안내: 위 목소리를 카카오내비 앱에서 먼저 받은 뒤 이 도구를 다시 실행해 주세요.");
    }
    for line in &report.skipped_inputs {
        println!("건너뜀: {line}");
    }
    for note in notices {
        println!("안내: {note}");
    }
    if report.written_voices.is_empty()
        && report.overwritten_voices.is_empty()
        && report.written_effects.is_empty()
        && report.overwritten_effects.is_empty()
        && report.tsv_status.is_none()
    {
        println!("변경된 파일이 없습니다.");
    }
}

fn default_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let dir = parent.to_path_buf();
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    roots
}
