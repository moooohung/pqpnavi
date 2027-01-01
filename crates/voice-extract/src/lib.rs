//! Extracts KakaoNavi voices and effects from a user's own app copy into PqpNavi's folder layout.

pub mod adb;
pub mod archive;
pub mod arsc;
pub mod auto;
pub mod gui;
pub mod mumu;
pub mod output;
pub mod strings;
mod style;

use std::path::Path;

use archive::ExtractedBundle;
use output::{WriteStatus, update_voices_tsv, write_file_atomic};

/// Summary of what was written or skipped during extraction.
#[derive(Default, Debug)]
pub struct ExtractReport {
    pub written_voices: Vec<String>,
    pub overwritten_voices: Vec<String>,
    pub skipped_existing_voices: Vec<String>,
    pub written_effects: Vec<String>,
    pub overwritten_effects: Vec<String>,
    pub skipped_existing_effects: Vec<String>,
    pub tsv_status: Option<WriteStatus>,
    pub skipped_inputs: Vec<String>,
}

/// Write all validated voices, effects, and `voices.tsv` into `<target_dir>/voices/`.
pub fn write_bundle(bundle: &ExtractedBundle, target_dir: &Path, overwrite: bool) -> Result<ExtractReport, String> {
    let all_ids: Vec<String> = bundle.voices.keys().cloned().collect();
    write_selected(bundle, &all_ids, target_dir, overwrite, &mut |_, _, _| true)
}

/// Write selected voices, all validated effects, and `voices.tsv` into `<target_dir>/voices/`.
/// Returning `false` from `on_progress` cancels cleanly between files.
pub fn write_selected(
    bundle: &ExtractedBundle,
    selected_ids: &[String],
    target_dir: &Path,
    overwrite: bool,
    on_progress: &mut dyn FnMut(usize, usize, &str) -> bool,
) -> Result<ExtractReport, String> {
    let voices_dir = target_dir.join("voices");
    let effects_dir = voices_dir.join("effects");
    let mut report = ExtractReport { skipped_inputs: bundle.skipped.clone(), ..Default::default() };

    let selected_voices: Vec<(&String, &Vec<u8>)> =
        selected_ids.iter().filter_map(|id| bundle.voices.get_key_value(id)).collect();
    let total = selected_voices.len() + bundle.effects.len();
    let mut done = 0usize;

    for (id, bytes) in selected_voices {
        let label = bundle.display_label(id);
        if !on_progress(done, total, &label) {
            return Ok(report);
        }
        let dest = voices_dir.join(format!("{id}.dlc"));
        match write_file_atomic(&dest, bytes, overwrite)? {
            WriteStatus::Written => report.written_voices.push(id.clone()),
            WriteStatus::Overwritten => report.overwritten_voices.push(id.clone()),
            WriteStatus::SkippedExisting => report.skipped_existing_voices.push(id.clone()),
        }
        done += 1;
        let _ = on_progress(done, total, &label);
    }

    for (name, bytes) in &bundle.effects {
        if !on_progress(done, total, name) {
            return Ok(report);
        }
        let dest = effects_dir.join(format!("{name}.mp3"));
        match write_file_atomic(&dest, bytes, overwrite)? {
            WriteStatus::Written => report.written_effects.push(name.clone()),
            WriteStatus::Overwritten => report.overwritten_effects.push(name.clone()),
            WriteStatus::SkippedExisting => report.skipped_existing_effects.push(name.clone()),
        }
        done += 1;
        let _ = on_progress(done, total, name);
    }

    if !selected_ids.is_empty() {
        let filtered_names = bundle
            .names
            .iter()
            .filter(|(id, _)| selected_ids.iter().any(|s| s == *id))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        report.tsv_status = update_voices_tsv(&voices_dir, &filtered_names, overwrite)?;
    }

    Ok(report)
}
