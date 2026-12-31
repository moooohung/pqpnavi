#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Windows GUI tool (with silent CLI switches for automation) for extracting KakaoNavi voices.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use pqpnavi_voice_extract::adb::{discover_emulator_ports, discover_emulator_roots, find_adb, pull_from_device};
use pqpnavi_voice_extract::archive::{ExtractedBundle, collect_from_paths};
use pqpnavi_voice_extract::gui::{DemoState, GuiLaunchOptions, run_gui};
use pqpnavi_voice_extract::output::{WriteStatus, detect_mod_dir};
use pqpnavi_voice_extract::{ExtractReport, strings, write_bundle};

#[derive(Parser, Debug)]
#[command(
    name = "pqpnavi-voice-extract",
    about = "본인 기기·에뮬레이터·앱 설치 파일에서 카카오내비 음성과 효과음을 PqpNavi 폴더로 추출합니다.",
    long_about = "본인이 카카오내비 앱에서 직접 내려받은 목소리(.dlc)와 앱 설치 파일의 기본 목소리·효과음을\n\
                  검증 후 PqpNavi/voices/ 구조로 저장합니다.\n\
                  이 도구는 카카오 서버에 접속하지 않으며, 루팅·패치·우회 작업을 하지 않습니다."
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

    /// (검증용) 시뮬레이션 상태로 창을 엽니다: found, running, done, unauthorized
    #[arg(long, hide = true)]
    demo_state: Option<String>,

    /// (검증용) 창 화면을 지정한 PNG 경로에 저장한 뒤 종료합니다.
    #[arg(long, hide = true)]
    screenshot: Option<PathBuf>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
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
    let _staging_guard = if use_phone {
        let adb_path = find_adb(cli.adb.as_deref()).ok_or_else(|| {
            "adb 실행 파일을 찾지 못했습니다. Android Platform-Tools를 설치하고 PATH에 추가하거나 --adb 옵션으로 경로를 지정해 주세요."
                .to_string()
        })?;
        println!("adb 경로: {}", adb_path.display());
        let staging = TempDirGuard::new()?;
        println!("기기/에뮬레이터에서 카카오내비 내려받은 목소리와 설치 파일을 가져오는 중...");
        let pulled = pull_from_device(&adb_path, &staging.0, &connect_addrs, None)?;
        println!("사용한 기기: {}", pulled.serial);
        input_paths.extend(pulled.apk_files);
        input_paths.extend(pulled.extra_dlc_files);
        notices = pulled.notices;
        Some(staging)
    } else {
        None
    };

    let bundle = collect_from_paths(&input_paths)?;
    drop(_staging_guard);

    if bundle.voices.is_empty() && bundle.effects.is_empty() {
        for line in &bundle.skipped {
            println!("건너뜀: {line}");
        }
        for note in &notices {
            println!("안내: {note}");
        }
        return Err("추출할 수 있는 유효한 음성(.dlc) 또는 효과음(snd_0/3/5.mp3)을 찾지 못했습니다.".into());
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
            "목소리 유지 ({}, --overwrite로 덮어쓰기 가능): {}",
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
            "효과음 유지 ({}, --overwrite로 덮어쓰기 가능): {}",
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
        println!("아직 내려받지 않은 목소리 ({}): {list}", missing.len());
        println!("안내: 위 목소리를 카카오내비 앱에서 직접 내려받은 뒤 이 도구를 다시 실행해 주세요.");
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

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("pqpnavi-voice-extract-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("임시 폴더를 만들지 못했습니다: {e}"))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
