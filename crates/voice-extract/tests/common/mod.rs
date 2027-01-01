//! Synthetic inputs shared by the test files.

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Minimal valid MPEG-1 Layer III frame (128 kbps, 44.1 kHz, 417 bytes).
pub fn synthetic_mp3(seed: u8) -> Vec<u8> {
    let mut frame = vec![seed; 417];
    frame[0] = 0xFF;
    frame[1] = 0xFB; // MPEG-1, Layer III, no CRC
    frame[2] = 0x90; // 128 kbps, 44100 Hz, no padding
    frame[3] = 0x00;
    frame
}

/// Minimal valid `.dlc` archive accepted by `navpack::Archive::parse`.
pub fn synthetic_dlc(entries: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let count = entries.len() as u16;
    let table_end = 2 + entries.len() * 10;
    let mut out = Vec::new();
    out.extend_from_slice(&count.to_be_bytes());
    let mut offset = table_end as u32;
    for (id, data) in entries {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in entries {
        out.extend_from_slice(data);
    }
    out
}

pub fn write_zip_bytes(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}
