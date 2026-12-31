//! Safe atomic output writing, `voices.tsv` merging, and game mod folder detection.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Outcome of writing a single output file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStatus {
    Written,
    Overwritten,
    SkippedExisting,
}

/// Write `bytes` to `dest` atomically (staging file in same directory + rename).
///
/// Existing files are left untouched unless `overwrite` is true.
pub fn write_file_atomic(dest: &Path, bytes: &[u8], overwrite: bool) -> Result<WriteStatus, String> {
    let existed = dest.exists();
    if existed && !overwrite {
        return Ok(WriteStatus::SkippedExisting);
    }
    let parent = dest.parent().ok_or_else(|| format!("상위 폴더를 확인할 수 없습니다: {}", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("폴더를 만들지 못했습니다 ({}): {e}", parent.display()))?;

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = dest.file_name().map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
    let tmp = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dest)?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("파일을 저장하지 못했습니다 ({}): {e}", dest.display()));
    }

    Ok(if existed { WriteStatus::Overwritten } else { WriteStatus::Written })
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
    let existing_text = match fs::read_to_string(&dest) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("기존 voices.tsv를 읽지 못했습니다 ({}): {e}", dest.display())),
    };
    let mut merged = existing_text.as_deref().map(parse_voices_tsv).unwrap_or_default();
    let mut changed = false;
    for (id, name) in new_names {
        match merged.get(id) {
            Some(old) if old == name => {}
            Some(_) if !overwrite => {}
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
