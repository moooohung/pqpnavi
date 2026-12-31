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

pub fn result_summary(written: usize, overwritten: usize, skipped: usize, effects_written: usize) -> String {
    format!(
        "목소리 저장 {written}개 · 덮어쓰기 {overwritten}개 · 그대로 둠 {skipped}개 · 효과음 저장 {effects_written}개"
    )
}

pub fn result_folder(path: &str) -> String {
    format!("저장 위치: {path}")
}

// File dialog titles
pub const DIALOG_PICK_FILES_TITLE: &str = "카카오내비 앱 파일 또는 .dlc 파일 선택";
pub const DIALOG_PICK_FOLDER_TITLE: &str = "카카오내비 목소리(.dlc) 또는 앱 파일 폴더 선택";
pub const DIALOG_PICK_TARGET_TITLE: &str = "저장할 PqpNavi 폴더 선택";
