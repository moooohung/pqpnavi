//! Reads KakaoNavi voices and effects from APKs, APKM/XAPK bundles, split-APK sets, or folders.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use navpack::{Archive, effect, mp3_duration_ms};
use zip::ZipArchive;

use crate::arsc::parse_raw_resource_paths;
use crate::output::parse_voices_tsv;

pub const DEFAULT_VOICE_ID: &str = "snd_default_woman_kor";

/// Read limits based on measured real KakaoNavi voice packs
/// (largest real `.dlc` observed: ~16 MiB; full 36-file set: ~121 MiB).
pub const MAX_DLC_BYTES: u64 = 64 * 1024 * 1024;
/// All voices of one import stay in memory of a 32-bit process.
pub const MAX_TOTAL_VOICE_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_EFFECT_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ARSC_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TSV_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_NESTED_APK_BYTES: u64 = 512 * 1024 * 1024;

/// Built-in display names declared in the KakaoNavi app itself.
pub const BUILTIN_VOICE_NAMES: &[(&str, &str)] = &[
    ("snd_default_woman_kor", "기본음성 (여성, 국문)"),
    ("snd_default_man_kor", "기본음성 (남성, 국문)"),
    ("snd_default_woman_eng", "기본음성 (여성, 영문)"),
    ("snd_default_man_eng", "기본음성 (남성, 영문)"),
];

/// All verified assets discovered in user-supplied inputs.
#[derive(Default)]
pub struct ExtractedBundle {
    /// Validated `.dlc` voice files keyed by voice ID.
    pub voices: BTreeMap<String, Vec<u8>>,
    /// Validated effect MP3 files keyed by effect name (`snd_0`, `snd_3`, `snd_5`).
    pub effects: BTreeMap<String, Vec<u8>>,
    /// Display names obtained from the app itself or an input `voices.tsv`.
    pub names: BTreeMap<String, String>,
    /// Full voice list found in an input `voices.tsv` (used to report voices not yet downloaded).
    pub catalog: BTreeMap<String, String>,
    /// Items that were skipped or could not be extracted, explained in Korean.
    pub skipped: Vec<String>,
}

impl ExtractedBundle {
    /// Populate `names` for extracted voices from built-in app defaults and any parsed TSV map.
    pub fn apply_names(&mut self, tsv_names: &BTreeMap<String, String>) {
        self.catalog = tsv_names.clone();
        for id in self.voices.keys() {
            if let Some(name) = tsv_names.get(id) {
                self.names.entry(id.clone()).or_insert_with(|| name.clone());
            } else if let Some((_, builtin)) = BUILTIN_VOICE_NAMES.iter().find(|(k, _)| k == id) {
                self.names.entry(id.clone()).or_insert_with(|| (*builtin).to_string());
            }
        }
    }

    /// Format a voice ID with its display name when known.
    pub fn display_label(&self, id: &str) -> String {
        match self.names.get(id) {
            Some(name) => format!("{name} ({id})"),
            None => id.to_string(),
        }
    }

    /// Voices listed in the input copy's `voices.tsv` catalog that were not present in the extracted set.
    pub fn missing_from_catalog(&self) -> Vec<(String, String)> {
        self.catalog
            .iter()
            .filter(|(id, _)| !self.voices.contains_key(*id))
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect()
    }

    fn insert_voice(&mut self, id: String, bytes: Vec<u8>, source_label: &str) {
        if !is_safe_id(&id) {
            self.skipped.push(format!("{source_label}: 안전하지 않은 목소리 ID({id})여서 건너뛰었습니다."));
            return;
        }
        if self.voices.contains_key(&id) {
            return;
        }
        if self.voices.values().map(Vec::len).sum::<usize>() + bytes.len() > MAX_TOTAL_VOICE_BYTES {
            self.skipped.push(format!(
                "{source_label}: 목소리 전체 크기가 허용 한도({} MiB)를 넘어 건너뛰었습니다.",
                MAX_TOTAL_VOICE_BYTES / (1024 * 1024)
            ));
            return;
        }
        match Archive::parse(bytes.clone()) {
            Ok(_) => {
                self.voices.insert(id, bytes);
            }
            Err(e) => {
                self.skipped.push(format!(
                    "{source_label}: 유효한 음성 파일(.dlc)이 아니거나 보호되어 있어 건너뛰었습니다 ({e})."
                ));
            }
        }
    }

    fn insert_effect(&mut self, name: &str, bytes: Vec<u8>, source_label: &str) {
        if !effect::EFFECTS.contains(&name) || self.effects.contains_key(name) {
            return;
        }
        if mp3_duration_ms(&bytes).is_some() {
            self.effects.insert(name.to_string(), bytes);
        } else {
            self.skipped.push(format!("{source_label}: 유효한 MP3 효과음이 아니어서 건너뛰었습니다."));
        }
    }
}

/// Collect voices, effects, and display names from any mix of files and directories.
pub fn collect_from_paths(paths: &[impl AsRef<Path>]) -> Result<ExtractedBundle, String> {
    let mut bundle = ExtractedBundle::default();
    let mut tsv_names = BTreeMap::new();
    let mut seen_archives = HashSet::new();

    for path in paths {
        let path = path.as_ref();
        if !path.exists() {
            return Err(format!("경로를 찾을 수 없습니다: {}", path.display()));
        }
        if path.is_dir() {
            collect_from_dir(path, &mut bundle, &mut tsv_names, &mut seen_archives)?;
        } else {
            collect_from_file(path, &mut bundle, &mut tsv_names, &mut seen_archives)?;
        }
    }

    bundle.apply_names(&tsv_names);
    Ok(bundle)
}

fn collect_from_dir(
    dir: &Path,
    bundle: &mut ExtractedBundle,
    tsv_names: &mut BTreeMap<String, String>,
    seen_archives: &mut HashSet<String>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("폴더를 열지 못했습니다 ({}): {e}", dir.display()))?;
    let mut children: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    children.sort();

    for child in children {
        if child.is_dir() {
            collect_from_dir(&child, bundle, tsv_names, seen_archives)?;
        } else if child.is_file() {
            collect_from_file(&child, bundle, tsv_names, seen_archives)?;
        }
    }
    Ok(())
}

fn collect_from_file(
    path: &Path,
    bundle: &mut ExtractedBundle,
    tsv_names: &mut BTreeMap<String, String>,
    seen_archives: &mut HashSet<String>,
) -> Result<(), String> {
    let label = path.display().to_string();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lower_name = file_name.to_ascii_lowercase();

    if matches!(ext.as_str(), "apk" | "apkm" | "xapk" | "zip") {
        if !seen_archives.insert(label.clone()) {
            return Ok(());
        }
        let file = fs::File::open(path).map_err(|e| format!("파일을 열지 못했습니다 ({label}): {e}"))?;
        read_zip_archive(file, &label, 0, bundle, tsv_names)?;
        return Ok(());
    }

    if is_car_path(&label) {
        return Ok(());
    }

    if lower_name == "default_snd" || lower_name.starts_with("default_snd.") {
        let bytes = fs::read(path).map_err(|e| format!("파일을 읽지 못했습니다 ({label}): {e}"))?;
        bundle.insert_voice(DEFAULT_VOICE_ID.to_string(), bytes, &label);
        return Ok(());
    }

    if ext == "dlc" {
        if is_incomplete_dlc_name(&lower_name) {
            return Ok(());
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            return Ok(());
        };
        let bytes = fs::read(path).map_err(|e| format!("파일을 읽지 못했습니다 ({label}): {e}"))?;
        bundle.insert_voice(stem.to_string(), bytes, &label);
        return Ok(());
    }

    if let Some(effect_name) = match_effect_name(&lower_name) {
        let bytes = fs::read(path).map_err(|e| format!("파일을 읽지 못했습니다 ({label}): {e}"))?;
        bundle.insert_effect(effect_name, bytes, &label);
        return Ok(());
    }

    if lower_name == "voices.tsv"
        && let Ok(text) = fs::read_to_string(path)
    {
        for (id, name) in parse_voices_tsv(&text) {
            tsv_names.entry(id).or_insert(name);
        }
    }

    Ok(())
}

fn read_zip_archive<R: Read + Seek>(
    reader: R,
    archive_label: &str,
    depth: usize,
    bundle: &mut ExtractedBundle,
    tsv_names: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    if depth > 2 {
        return Ok(());
    }
    let mut zip = ZipArchive::new(reader).map_err(|e| format!("압축 파일을 열지 못했습니다 ({archive_label}): {e}"))?;

    // First pass: resolve raw resource names from resources.arsc if present.
    let mut arsc_raw_paths = BTreeMap::new();
    if let Ok(mut arsc_entry) = zip.by_name("resources.arsc")
        && !arsc_entry.encrypted()
    {
        match read_entry_bounded(&mut arsc_entry, MAX_ARSC_BYTES, &format!("{archive_label}!/resources.arsc")) {
            Ok(buf) => {
                for (res_name, res_path) in parse_raw_resource_paths(&buf) {
                    arsc_raw_paths.insert(res_path, res_name);
                }
            }
            Err(msg) => bundle.skipped.push(msg),
        }
    }

    let entry_count = zip.len();
    for i in 0..entry_count {
        let mut entry = match zip.by_index(i) {
            Ok(e) => e,
            Err(zip::result::ZipError::UnsupportedArchive(_)) => {
                bundle.skipped.push(format!("{archive_label}: 지원하지 않거나 보호된 항목(#{i})을 건너뛰었습니다."));
                continue;
            }
            Err(e) => {
                bundle.skipped.push(format!("{archive_label}: 항목(#{i})을 읽지 못했습니다 ({e})."));
                continue;
            }
        };

        if entry.is_dir() {
            continue;
        }

        let entry_name = match entry.name() {
            Ok(name) => name.replace('\\', "/"),
            Err(e) => {
                bundle.skipped.push(format!("{archive_label}: 항목(#{i})의 이름을 읽지 못했습니다 ({e})."));
                continue;
            }
        };
        let entry_label = format!("{archive_label}!/{entry_name}");
        let lower = entry_name.to_ascii_lowercase();
        let file_name = lower.rsplit('/').next().unwrap_or(&lower);

        if entry.encrypted() {
            if is_interesting_entry(&entry_name, &lower, file_name, &arsc_raw_paths) {
                bundle.skipped.push(format!("{entry_label}: 암호화된 항목이라 추출할 수 없습니다."));
            }
            continue;
        }

        // Nested APK inside APKM / XAPK / split bundle.
        if lower.ends_with(".apk") && depth < 2 {
            match read_entry_bounded(&mut entry, MAX_NESTED_APK_BYTES, &entry_label) {
                Ok(buf) => {
                    let _ = read_zip_archive(Cursor::new(buf), &entry_label, depth + 1, bundle, tsv_names);
                }
                Err(msg) => bundle.skipped.push(msg),
            }
            continue;
        }

        if is_car_path(&entry_name) {
            continue;
        }

        // Check resources.arsc mapping first (handles obfuscated resource filenames like `res/ab.mp3`).
        if let Some(res_name) = arsc_raw_paths.get(&entry_name) {
            if res_name == "default_snd" {
                match read_entry_bounded(&mut entry, MAX_DLC_BYTES, &entry_label) {
                    Ok(bytes) => bundle.insert_voice(DEFAULT_VOICE_ID.to_string(), bytes, &entry_label),
                    Err(msg) => bundle.skipped.push(msg),
                }
                continue;
            }
            if let Some(effect_name) = match_effect_name(res_name) {
                match read_entry_bounded(&mut entry, MAX_EFFECT_BYTES, &entry_label) {
                    Ok(bytes) => bundle.insert_effect(effect_name, bytes, &entry_label),
                    Err(msg) => bundle.skipped.push(msg),
                }
                continue;
            }
        }

        // Direct path/name checks.
        if file_name == "default_snd" || file_name.starts_with("default_snd.") {
            match read_entry_bounded(&mut entry, MAX_DLC_BYTES, &entry_label) {
                Ok(bytes) => bundle.insert_voice(DEFAULT_VOICE_ID.to_string(), bytes, &entry_label),
                Err(msg) => bundle.skipped.push(msg),
            }
            continue;
        }

        if lower.ends_with(".dlc") {
            if is_incomplete_dlc_name(file_name) {
                continue;
            }
            let stem = entry_name.rsplit('/').next().unwrap_or(&entry_name);
            let stem = stem.strip_suffix(".dlc").or_else(|| stem.strip_suffix(".DLC")).unwrap_or(stem);
            match read_entry_bounded(&mut entry, MAX_DLC_BYTES, &entry_label) {
                Ok(bytes) => bundle.insert_voice(stem.to_string(), bytes, &entry_label),
                Err(msg) => bundle.skipped.push(msg),
            }
            continue;
        }

        if let Some(effect_name) = match_effect_name(file_name) {
            match read_entry_bounded(&mut entry, MAX_EFFECT_BYTES, &entry_label) {
                Ok(bytes) => bundle.insert_effect(effect_name, bytes, &entry_label),
                Err(msg) => bundle.skipped.push(msg),
            }
            continue;
        }

        if file_name == "voices.tsv" {
            match read_entry_bounded(&mut entry, MAX_TSV_BYTES, &entry_label) {
                Ok(bytes) => {
                    if let Ok(text) = String::from_utf8(bytes) {
                        for (id, name) in parse_voices_tsv(&text) {
                            tsv_names.entry(id).or_insert(name);
                        }
                    }
                }
                Err(msg) => bundle.skipped.push(msg),
            }
        }
    }

    Ok(())
}

fn read_entry_bounded(entry: &mut impl Read, max_bytes: u64, label: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    entry.take(limit).read_to_end(&mut buf).map_err(|e| format!("{label}: 항목을 읽지 못했습니다 ({e})."))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{label}: 파일 크기가 허용 한도({} MiB)를 넘어 건너뛰었습니다.",
            max_bytes / (1024 * 1024)
        ));
    }
    Ok(buf)
}

fn is_interesting_entry(
    entry_name: &str,
    lower: &str,
    file_name: &str,
    arsc_raw_paths: &BTreeMap<String, String>,
) -> bool {
    arsc_raw_paths.contains_key(entry_name)
        || lower.ends_with(".dlc")
        || lower.ends_with(".apk")
        || file_name.starts_with("default_snd")
        || match_effect_name(file_name).is_some()
}

fn match_effect_name(name: &str) -> Option<&'static str> {
    let stem = name.strip_suffix(".mp3").unwrap_or(name);
    effect::EFFECTS.iter().copied().find(|&e| e == stem)
}

fn is_car_path(path: &str) -> bool {
    path.split(['/', '\\']).any(|seg| seg.eq_ignore_ascii_case("car"))
}

fn is_incomplete_dlc_name(lower_name: &str) -> bool {
    lower_name.ends_with("_info.dlc") || lower_name.ends_with("_temp.dlc")
}

/// Reject path separators, parent traversal, and empty IDs.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !id.chars().any(char::is_control)
}
