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

/// Mod folders of every GTA IV or GTA 6 install on this PC that really has PqpNavi: found through
/// Steam's libraries, Rockstar's registry entries, running games and `search_roots`.
pub fn detect_all_mod_dirs(search_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = search_roots.to_vec();
    #[cfg(windows)]
    {
        candidates.extend(steam_game_dirs());
        candidates.extend(rockstar_game_dirs());
        candidates.extend(running_game_dirs());
    }
    installed_mod_dirs(&candidates)
}

/// The `PqpNavi` folder of each candidate where the mod is installed: `PqpNavi.asi` in the folder,
/// its `plugins` or `scripts`, or the title with the `PqpNavi6.dll` that `gta6-install` puts beside it.
pub fn installed_mod_dirs(candidates: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen = Vec::new();
    for dir in candidates {
        let mut bases: Vec<PathBuf> = [dir.clone(), dir.join("plugins"), dir.join("scripts")]
            .into_iter()
            .filter(|base| base.join("PqpNavi.asi").is_file())
            .collect();
        if dir.join("game_scarlett_master.exe").is_file() && dir.join("PqpNavi6.dll").is_file() {
            bases.push(dir.clone());
        }
        for base in bases {
            let target = base.join("PqpNavi");
            let key = target.to_string_lossy().replace('/', "\\").to_lowercase();
            if !seen.contains(&key) {
                seen.push(key);
                found.push(target);
            }
        }
    }
    found
}

/// The library folders listed in Steam's `steamapps/libraryfolders.vdf`.
pub fn parse_steam_library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("\"path\"")?.trim();
            let value = rest.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(value.replace("\\\\", "\\")))
        })
        .collect()
}

#[cfg(windows)]
fn registry_dirs(hive: winreg::HKEY, key: &str, value: &str) -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let mut dirs = Vec::new();
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(key, KEY_READ | view) else {
            continue;
        };
        if let Ok(text) = key.get_value::<String, _>(value) {
            dirs.push(PathBuf::from(text.trim().trim_matches('"')));
        }
    }
    dirs
}

#[cfg(windows)]
fn steam_game_dirs() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut libraries = registry_dirs(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath");
    libraries.extend(registry_dirs(HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"));
    for steam in libraries.clone() {
        if let Ok(vdf) = fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
            libraries.extend(parse_steam_library_paths(&vdf));
        }
    }
    let mut games = Vec::new();
    for library in libraries {
        let Ok(entries) = fs::read_dir(library.join("steamapps").join("common")) else {
            continue;
        };
        for game in entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()) {
            games.push(game.join("GTAIV"));
            games.push(game);
        }
    }
    games
}

#[cfg(windows)]
fn rockstar_game_dirs() -> Vec<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    let mut dirs = Vec::new();
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        let Ok(games) =
            RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(r"SOFTWARE\Rockstar Games", KEY_READ | view)
        else {
            continue;
        };
        for name in games.enum_keys().filter_map(Result::ok) {
            if let Ok(game) = games.open_subkey_with_flags(&name, KEY_READ | view)
                && let Ok(folder) = game.get_value::<String, _>("InstallFolder")
            {
                let folder = PathBuf::from(folder.trim().trim_matches('"'));
                dirs.push(folder.join("GTAIV"));
                dirs.push(folder);
            }
        }
    }
    dirs
}

/// Folders of running GTA games; the GTA 6 engines run from folders inside the game folder.
#[cfg(windows)]
fn running_game_dirs() -> Vec<PathBuf> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    const GAMES: &[&str] = &["GTAIV.exe", "game_scarlett_master.exe", "victory.exe", "leonida.exe"];
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    system
        .processes()
        .values()
        .filter(|p| GAMES.iter().any(|g| p.name().eq_ignore_ascii_case(g)))
        .filter_map(|p| p.exe())
        .flat_map(|exe| exe.ancestors().skip(1).take(4).map(Path::to_path_buf))
        .collect()
}
