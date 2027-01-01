//! All user-visible strings for the PqpNavi KakaoNavi voice extractor window.
//!
//! Kept in a single file so a writer can revise the wording without touching UI logic.

pub const WINDOW_TITLE: &str = "PqpNavi 카카오내비 음성 가져오기";
pub const SUBTITLE: &str =
    "본인이 쓰는 앱이나 기기에서 개인 용도로만 가져오세요. 가져온 파일은 다시 배포할 수 없습니다.";

// Source section
pub const SECTION_SOURCES: &str = "1. 가져올 곳";
pub const BTN_REFRESH: &str = "다시 찾기";
pub const BTN_PICK_FILES: &str = "파일 선택...";
pub const BTN_PICK_FOLDER: &str = "폴더 선택...";
pub const DROP_HINT: &str = "또는 .apk / .apkm / .xapk / .dlc 파일이나 폴더를 이 창으로 끌어다 놓으세요.";
pub const SOURCE_EMPTY: &str = "찾은 기기나 파일이 없습니다. 에뮬레이터를 켜거나 휴대폰을 연결한 뒤 '다시 찾기'를 누르세요. 위 버튼으로 파일이나 폴더를 직접 고를 수도 있습니다.";
pub const SOURCE_ADB_MISSING: &str = "adb를 찾지 못했습니다. PC에 에뮬레이터가 설치되어 있는지 확인하거나 Android Platform-Tools를 설치한 뒤 '다시 찾기'를 눌러 주세요.";
pub const SOURCE_DEVICE_READY: &str = "연결됨";
pub const SOURCE_DEVICE_UNAUTHORIZED: &str = "USB 디버깅 허용 필요";
pub const SOURCE_DEVICE_OFFLINE: &str = "연결 끊김";
pub const SOURCE_DEVICE_EMU_HINT: &str = "PC 에뮬레이터";
pub const SOURCE_DEVICE_PHONE_HINT: &str = "안드로이드 휴대폰";
pub const SOURCE_LOCAL_FILE: &str = "PC 파일/폴더";
pub const BTN_SCAN_SOURCE: &str = "불러오기";
pub const BTN_REMOVE_SOURCE: &str = "제거";

// Voices section
pub const SECTION_VOICES: &str = "2. 목소리 목록";
pub const BTN_SELECT_ALL: &str = "전체 선택";
pub const BTN_SELECT_NONE: &str = "전체 해제";
pub const VOICES_EMPTY: &str = "위에서 가져올 곳을 불러오면 목소리 목록이 나옵니다.";
pub const STATE_READY: &str = "준비됨";
pub const STATE_EXISTS: &str = "이미 있음";
pub const STATE_NOT_DOWNLOADED: &str = "앱에서 아직 안 받음";
pub const STATE_UNREADABLE: &str = "읽을 수 없음";
pub const ROW_DOWNLOADED_IN_APP: &str = "앱에서 받은 목소리";
pub const EFFECTS_LABEL: &str = "함께 찾은 효과음";
pub const EFFECTS_NONE: &str = "찾은 효과음 없음";

pub fn selected_summary(selected: usize, ready: usize, missing: usize) -> String {
    format!("선택 {selected}개 / 준비됨 {ready}개 / 앱에서 아직 안 받음 {missing}개")
}

pub fn missing_voice_hint(count: usize) -> String {
    format!("앱에서 아직 안 받은 목소리가 {count}개 있습니다. 카카오내비 앱에서 먼저 받은 뒤 다시 불러오세요.")
}

// Target section
pub const SECTION_TARGET: &str = "3. 저장할 PqpNavi 폴더";
pub const BTN_PICK_TARGET: &str = "폴더 변경...";
pub const TARGET_AUTO_DETECTED: &str = "게임 모드 폴더를 자동으로 찾았습니다.";
pub const TARGET_MANUAL: &str = "이 폴더의 voices 폴더(<폴더>/voices/)에 저장됩니다.";
pub const CHECK_OVERWRITE: &str = "이미 있는 파일 덮어쓰기";

// Actions & progress
pub const BTN_EXTRACT: &str = "선택한 목소리 가져오기";
pub const BTN_CANCEL: &str = "취소";
pub const BTN_OPEN_FOLDER: &str = "폴더 열기";
pub const PROGRESS_SCANNING: &str = "기기와 파일에서 목소리를 찾는 중...";
pub const PROGRESS_EXTRACTING: &str = "목소리와 효과음을 가져오는 중...";
pub const PROGRESS_CANCELLED: &str = "취소되었습니다. 이미 저장된 파일은 그대로 남아 있습니다.";
pub const PROGRESS_CANCELLING: &str = "취소하는 중...";

pub fn progress_item(current: usize, total: usize, label: &str) -> String {
    format!("({current}/{total}) {label}")
}

// Results & errors
pub const RESULT_TITLE_DONE: &str = "가져오기가 끝났습니다.";
pub const RESULT_TITLE_PARTIAL: &str = "새로 가져올 파일이 없습니다.";
pub const ERROR_TITLE: &str = "문제가 생겼습니다";
pub const ERROR_UNAUTHORIZED_DETAIL: &str =
    "휴대폰 화면에 뜬 'USB 디버깅 허용' 창에서 허용을 누른 뒤 '다시 찾기'를 눌러 주세요.";
pub const ERROR_NO_DEVICE_NEXT: &str = "에뮬레이터가 켜져 있는지 확인하거나, 휴대폰의 USB 케이블과 USB 디버깅 설정을 확인한 뒤 '다시 찾기'를 눌러 주세요. PC의 파일이나 폴더를 직접 골라도 됩니다.";
pub const ERROR_NO_VOICE_SELECTED: &str = "가져올 목소리를 하나 이상 선택해 주세요.";
pub const ERROR_EMPTY_TARGET: &str = "저장할 PqpNavi 폴더를 선택하거나 경로를 입력해 주세요.";
pub const NOTICE_INTERNAL_NO_ROOT: &str = "앱에서 받은 목소리는 앱 전용 내부 저장소에 있어, 루팅하지 않은 일반 휴대폰이나 루트 설정이 꺼진 에뮬레이터에서는 읽을 수 없습니다. PC 에뮬레이터의 루트 설정을 켠 뒤 다시 불러오거나, 복사해 둔 .dlc 폴더를 선택해 주세요.";

pub fn notice_internal_root_manager(manager: &str) -> String {
    format!(
        "이 기기에 {manager}가 설치되어 있지만 셸의 루트 권한이 아직 꺼져 있어 앱에서 받은 목소리를 읽을 수 없습니다. 에뮬레이터에서 {manager} 앱을 열고 슈퍼유저 목록에서 'Shell'(com.android.shell)을 허용한 뒤 다시 불러와 주세요."
    )
}

pub fn result_summary(written: usize, overwritten: usize, skipped: usize, effects_written: usize) -> String {
    let mut parts = Vec::new();
    if written > 0 {
        parts.push(format!("목소리 {written}개 저장"));
    }
    if overwritten > 0 {
        parts.push(format!("덮어쓰기 {overwritten}개"));
    }
    if skipped > 0 {
        parts.push(format!("그대로 둠 {skipped}개"));
    }
    if effects_written > 0 {
        parts.push(format!("효과음 {effects_written}개"));
    }
    if parts.is_empty() { "바뀐 파일이 없습니다.".to_string() } else { parts.join(" · ") }
}

pub fn result_folder(path: &str) -> String {
    format!("저장 위치: {path}")
}

// Auto one-button flow
pub const BTN_AUTO_START: &str = "목소리 자동으로 가져오기";
pub const BTN_ADVANCED_TOGGLE: &str = "직접 선택 (고급)";
pub const BTN_ALLOW_AND_CONTINUE: &str = "허용하고 계속하기";
pub const BTN_START_MUMU: &str = "에뮬레이터 실행하기";
pub const AUTO_IDLE_HINT: &str =
    "에뮬레이터의 카카오내비에서 목소리와 효과음을 자동으로 찾아 게임 모드 폴더에 넣습니다.";
pub const AUTO_FINDING_EMULATOR: &str = "에뮬레이터를 찾는 중...";
pub const AUTO_STARTING_EMULATOR: &str = "에뮬레이터를 켜는 중...";
pub const AUTO_RESTARTING_EMULATOR: &str = "루트 설정을 적용하려고 에뮬레이터를 다시 켜는 중...";
pub const AUTO_ENABLING_ROOT: &str = "루트 권한을 잠시 켜는 중...";
pub const AUTO_READING_VOICES: &str = "받은 목소리와 이름을 읽는 중...";
pub const AUTO_WRITING: &str = "게임 모드 폴더에 저장하는 중...";
pub const AUTO_RESTORING_ROOT: &str = "잠시 켠 권한을 다시 끄는 중...";
pub const AUTO_NO_MUMU_FOUND: &str = "켜진 에뮬레이터나 설치된 MuMu를 찾지 못했습니다. 에뮬레이터를 켠 뒤 다시 시도하거나, '직접 선택 (고급)'에서 파일을 골라 주세요.";
pub const AUTO_PROMPT_KERNELSU: &str =
    "앱에서 받은 목소리를 읽으려면 KernelSU의 'Shell'(셸) 권한을 잠시 켜야 합니다. 끝나면 바로 다시 끕니다.";
pub const AUTO_PROMPT_MUMU_AND_KERNELSU: &str = "앱에서 받은 목소리를 읽으려면 MuMu 루트 설정(에뮬레이터 재시작 필요)과 KernelSU의 'Shell'(셸) 권한을 잠시 켜야 합니다. 끝나면 모두 다시 끕니다.";
pub const AUTO_WAITING_DOWNLOAD: &str =
    "카카오내비 앱에 받은 목소리가 아직 없습니다. 열린 앱에서 원하는 목소리를 받으면 자동으로 계속합니다.";
pub const AUTO_KAKAONAVI_MISSING: &str =
    "에뮬레이터에 카카오내비가 없습니다. 열린 Play 스토어에서 설치한 뒤 다시 시도해 주세요.";
pub const BTN_BACK_TO_AUTO: &str = "자동 가져오기로 돌아가기";
pub const AUTO_PROMPT_MUMU_ONLY: &str =
    "앱에서 받은 목소리를 읽으려면 MuMu 루트 설정(에뮬레이터 재시작 필요)을 잠시 켜야 합니다. 끝나면 다시 끕니다.";
pub const AUTO_CANCELLED: &str = "취소했습니다.";
pub const AUTO_INCOMPLETE_TITLE: &str = "앱에서 받은 목소리를 모두 가져오지는 못했습니다.";
pub const AUTO_UNAUTHORIZED: &str = "휴대폰 화면에 뜬 'USB 디버깅 허용' 창에서 허용을 누른 뒤 다시 시도해 주세요.";
pub const AUTO_BOOT_TIMEOUT: &str = "에뮬레이터가 시간 안에 켜지지 않았습니다. 직접 켠 뒤 다시 시도해 주세요.";
pub const AUTO_NOTHING_FOUND: &str =
    "카카오내비에서 목소리와 효과음을 찾지 못했습니다. 앱에서 목소리를 받았는지 확인한 뒤 다시 시도해 주세요.";
pub const AUTO_NO_DOWNLOAD: &str =
    "받은 목소리가 없어 기본 목소리와 효과음만 가져왔습니다. 카카오내비에서 목소리를 받은 뒤 다시 실행해 주세요.";
pub const AUTO_ROOT_STILL_OFF: &str =
    "루트 권한을 켜지 못해 앱에서 받은 목소리는 읽지 못했습니다. 에뮬레이터에서 권한을 허용한 뒤 다시 시도해 주세요.";
pub const AUTO_NEEDS_YES: &str = "권한 허용이 필요합니다. --yes를 붙이면 묻지 않고 진행합니다.";
pub const CLI_AUTO_NEEDS_NO_INPUT: &str = "--auto는 파일 경로, --phone, --emulator와 함께 쓸 수 없습니다.";
pub const KERNELSU_SWITCH_NOT_FOUND: &str = "KernelSU 화면에서 'Shell'(com.android.shell) 스위치를 찾지 못했습니다. KernelSU 앱의 슈퍼유저 목록에서 직접 허용한 뒤 다시 시도해 주세요.";
pub const KERNELSU_SWITCH_NOT_APPLIED: &str = "KernelSU의 'Shell'(셸) 권한을 바꾸지 못했습니다. KernelSU 앱의 슈퍼유저 목록에서 직접 허용한 뒤 다시 시도해 주세요.";
pub const SCREEN_READ_FAILED: &str =
    "에뮬레이터 화면을 읽지 못했습니다. 에뮬레이터가 켜져 있는지 확인한 뒤 다시 시도해 주세요.";
pub const SCREEN_TAP_FAILED: &str =
    "에뮬레이터 화면을 누르지 못했습니다. 에뮬레이터 창을 앞으로 띄운 뒤 다시 시도해 주세요.";
pub const RESTORE_KERNELSU_FAILED: &str = "KernelSU의 'Shell'(셸) 권한을 다시 끄지 못했습니다. KernelSU 앱의 슈퍼유저 목록에서 'Shell'(com.android.shell)을 직접 꺼 주세요.";
pub const RESTORE_MUMU_NEXT_BOOT: &str = "MuMu 루트 설정을 다시 껐습니다. 다음에 에뮬레이터를 켤 때부터 적용됩니다.";

pub fn restore_mumu_failed(index: u32) -> String {
    format!("MuMu #{index}의 루트 설정을 끄지 못했습니다. MuMu 설정에서 직접 꺼 주세요.")
}

pub fn confirm_start_mumu(name: &str) -> String {
    format!("켜진 에뮬레이터가 없습니다. {name}을(를) 켤까요?")
}

pub fn auto_prompt_target(name: &str) -> String {
    format!("설정을 바꿀 에뮬레이터: {name}")
}

pub fn internal_pulled(count: usize) -> String {
    format!("앱에서 받은 목소리 {count}개")
}

pub fn internal_failed(count: usize) -> String {
    format!("앱에서 받은 목소리 {count}개는 파일이 온전하지 않아 가져오지 않았습니다.")
}

pub fn screen_evidence(path: &str) -> String {
    format!("화면 기록: {path}")
}

pub fn auto_writing_to(path: &str) -> String {
    format!("저장하는 중: {path}")
}

pub fn auto_voice_total(voices: usize, named: usize) -> String {
    if named == voices {
        format!("목소리 {voices}개")
    } else {
        format!("목소리 {voices}개 (이름 {named}개)")
    }
}

pub fn auto_done_summary(
    written: usize,
    overwritten: usize,
    skipped: usize,
    effects: usize,
    target_count: usize,
) -> String {
    let mut parts = Vec::new();
    if written > 0 {
        parts.push(format!("저장 {written}개"));
    }
    if overwritten > 0 {
        parts.push(format!("덮어쓰기 {overwritten}개"));
    }
    if skipped > 0 {
        parts.push(format!("그대로 둠 {skipped}개"));
    }
    if effects > 0 {
        parts.push(format!("효과음 {effects}개"));
    }
    let body = if parts.is_empty() { "바뀐 파일이 없습니다.".to_string() } else { parts.join(" · ") };
    if target_count > 1 { format!("모드 폴더 {target_count}곳 · {body}") } else { body }
}

// File dialog titles
pub const DIALOG_PICK_FILES_TITLE: &str = "카카오내비 앱 파일 또는 .dlc 파일 선택";
pub const DIALOG_PICK_FOLDER_TITLE: &str = "카카오내비 목소리(.dlc) 또는 앱 파일 폴더 선택";
pub const DIALOG_PICK_TARGET_TITLE: &str = "저장할 PqpNavi 폴더 선택";
