//! Safe atomic output writing, `voices.tsv` merging, and game mod folder detection.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// Outcome of writing a single output file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStatus {
    Written,
    Overwritten,
    SkippedExisting,
}

/// Write `bytes` to `dest` atomically (temp file in same directory + persist).
///
/// Existing files are left untouched unless `overwrite` is true.
pub fn write_file_atomic(dest: &Path, bytes: &[u8], overwrite: bool) -> Result<WriteStatus, String> {
    if !overwrite && dest.exists() {
        return Ok(WriteStatus::SkippedExisting);
    }
    let parent = dest.parent().ok_or_else(|| format!("상위 폴더를 확인할 수 없습니다: {}", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("폴더를 만들지 못했습니다 ({}): {e}", parent.display()))?;

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("임시 파일을 만들지 못했습니다 ({}): {e}", dest.display()))?;
    if let Err(e) = tmp.write_all(bytes).and_then(|()| tmp.as_file().sync_all()) {
        return Err(format!("파일을 저장하지 못했습니다 ({}): {e}", dest.display()));
    }

    if overwrite {
        let existed = dest.exists();
        tmp.persist(dest).map_err(|e| format!("파일을 저장하지 못했습니다 ({}): {}", dest.display(), e.error))?;
        Ok(if existed { WriteStatus::Overwritten } else { WriteStatus::Written })
    } else {
        match tmp.persist_noclobber(dest) {
            Ok(_) => Ok(WriteStatus::Written),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(WriteStatus::SkippedExisting),
            Err(e) => Err(format!("파일을 저장하지 못했습니다 ({}): {}", dest.display(), e.error)),
        }
    }
}

/// Parse `id<TAB>name` lines from a `voices.tsv` string.
pub fn parse_voices_tsv(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((id, name)) = trimmed.split_once('\t') {
            let id = id.trim();
            let name = name.trim();
            if !id.is_empty() && !name.is_empty() {
                map.insert(id.to_string(), name.to_string());
            }
        }
    }
    map
}

/// Merge newly discovered display names into `<voices_dir>/voices.tsv` atomically.
/// Returns `None` if no changes were needed.
pub fn update_voices_tsv(
    voices_dir: &Path,
    new_names: &BTreeMap<String, String>,
    overwrite: bool,
) -> Result<Option<WriteStatus>, String> {
    if new_names.is_empty() {
        return Ok(None);
    }
    let dest = voices_dir.join("voices.tsv");
    let existing_bytes = match fs::read(&dest) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("기존 voices.tsv를 읽지 못했습니다 ({}): {e}", dest.display())),
    };
    if !overwrite && let Some(raw) = &existing_bytes {
        let existing_text = String::from_utf8_lossy(raw);
        let existing_map = parse_voices_tsv(&existing_text);
        let mut additions = Vec::new();
        for (id, name) in new_names {
            if !existing_map.contains_key(id) {
                additions.push((id, name));
            }
        }
        if additions.is_empty() {
            return Ok(None);
        }
        let mut out = raw.clone();
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        for (id, name) in additions {
            out.extend_from_slice(id.as_bytes());
            out.push(b'\t');
            out.extend_from_slice(name.as_bytes());
            out.push(b'\n');
        }
        let status = write_file_atomic(&dest, &out, true)?;
        return Ok(Some(if status == WriteStatus::Written { WriteStatus::Overwritten } else { status }));
    }

    let existing_text = existing_bytes.as_deref().map(|b| String::from_utf8_lossy(b).into_owned());
    let mut merged = existing_text.as_deref().map(parse_voices_tsv).unwrap_or_default();
    let mut changed = false;
    for (id, name) in new_names {
        match merged.get(id) {
            Some(old) if old == name => {}
            _ => {
                merged.insert(id.clone(), name.clone());
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    let mut out = String::new();
    for (id, name) in merged {
        out.push_str(&id);
        out.push('\t');
        out.push_str(&name);
        out.push('\n');
    }
    let status = write_file_atomic(&dest, out.as_bytes(), true)?;
    Ok(Some(if existing_text.is_some() { WriteStatus::Overwritten } else { status }))
}

/// Look for an obvious GTA IV or GTA 6 PqpNavi mod base directory starting from `search_roots`.
pub fn detect_mod_dir(search_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in search_roots {
        if !root.is_dir() {
            continue;
        }
        // Already inside or pointing directly at `PqpNavi`.
        if root.file_name().is_some_and(|n| n.eq_ignore_ascii_case("PqpNavi")) {
            return Some(root.clone());
        }
        // GTA 6 game folder (`game_scarlett_master.exe` or `PqpNavi6.dll`).
        if root.join("game_scarlett_master.exe").is_file() || root.join("PqpNavi6.dll").is_file() {
            return Some(root.join("PqpNavi"));
        }
        // GTA IV plugins folder (`PqpNavi.asi` directly in root).
        if root.join("PqpNavi.asi").is_file() {
            return Some(root.join("PqpNavi"));
        }
        // GTA IV root folder with `plugins/PqpNavi.asi`.
        if root.join("plugins").join("PqpNavi.asi").is_file() {
            return Some(root.join("plugins").join("PqpNavi"));
        }
        // GTA IV root folder with `GTAIV.exe` and `plugins/` directory.
        if root.join("GTAIV.exe").is_file() && root.join("plugins").is_dir() {
            return Some(root.join("plugins").join("PqpNavi"));
        }
        if root.join("GTAIV.exe").is_file() {
            return Some(root.join("PqpNavi"));
        }
    }
    None
}
