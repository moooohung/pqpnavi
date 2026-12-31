//! Minimal Android `resources.arsc` parser for resolving `res/raw/*` entries even when paths are obfuscated.

use std::collections::HashMap;

const RES_STRING_POOL_TYPE: u16 = 0x0001;
const RES_TABLE_TYPE: u16 = 0x0002;
const RES_TABLE_PACKAGE_TYPE: u16 = 0x0200;
const RES_TABLE_TYPE_TYPE: u16 = 0x0201;

const UTF8_FLAG: u32 = 1 << 8;
const TYPE_STRING: u8 = 0x03;
const NO_ENTRY: u32 = u32::MAX;
const FLAG_SPARSE: u8 = 0x01;
const FLAG_OFFSET16: u8 = 0x02;

/// Maps raw resource names (e.g. `"default_snd"`, `"snd_0"`) to archive paths (e.g. `"res/ab.mp3"`).
pub fn parse_raw_resource_paths(data: &[u8]) -> HashMap<String, String> {
    parse_raw_resource_paths_checked(data).unwrap_or_default()
}

/// Same as [`parse_raw_resource_paths`], but returns an error on malformed chunk headers.
pub fn parse_raw_resource_paths_checked(data: &[u8]) -> Result<HashMap<String, String>, String> {
    let mut result = HashMap::new();
    let Some((header_type, header_size, total_size)) = read_chunk_header(data, 0) else {
        return Ok(result);
    };
    if header_type != RES_TABLE_TYPE {
        return Ok(result);
    }
    if header_size < 12 || total_size < header_size || total_size > data.len() {
        return Err(format!("잘못된 resources.arsc 헤더 크기 (header={header_size}, total={total_size})."));
    }
    let data = &data[..total_size];
    let mut global_strings = Vec::new();
    let mut pos = header_size;

    while pos + 8 <= data.len() {
        let Some((chunk_type, chunk_header_size, chunk_size)) = read_chunk_header(data, pos) else {
            break;
        };
        if chunk_header_size < 8 || chunk_size < chunk_header_size || pos + chunk_size > data.len() {
            return Err(format!(
                "잘못된 resources.arsc 청크 크기 (offset={pos}, header={chunk_header_size}, size={chunk_size})."
            ));
        }
        let chunk = &data[pos..pos + chunk_size];
        match chunk_type {
            RES_STRING_POOL_TYPE => {
                if let Some(pool) = parse_string_pool(chunk) {
                    global_strings = pool;
                }
            }
            RES_TABLE_PACKAGE_TYPE => {
                parse_package(chunk, chunk_header_size, &global_strings, &mut result)?;
            }
            _ => {}
        }
        pos += chunk_size;
    }
    Ok(result)
}

fn parse_package(
    chunk: &[u8],
    header_size: usize,
    global_strings: &[String],
    out: &mut HashMap<String, String>,
) -> Result<(), String> {
    // ResTable_package header needs at least 284 bytes (header + id + name[256] + typeStrings + lastPublicType + keyStrings + lastPublicKey).
    if header_size < 284 || chunk.len() < header_size {
        return Ok(());
    }
    let type_strings_off = read_u32(chunk, 268).unwrap_or(0) as usize;
    let key_strings_off = read_u32(chunk, 276).unwrap_or(0) as usize;
    let type_strings = chunk.get(type_strings_off..).and_then(parse_string_pool).unwrap_or_default();
    let key_strings = chunk.get(key_strings_off..).and_then(parse_string_pool).unwrap_or_default();

    let mut pos = header_size;
    while pos + 8 <= chunk.len() {
        let Some((c_type, c_header_size, c_size)) = read_chunk_header(chunk, pos) else {
            break;
        };
        if c_header_size < 8 || c_size < c_header_size || pos + c_size > chunk.len() {
            return Err(format!(
                "잘못된 resources.arsc 패키지 청크 크기 (offset={pos}, header={c_header_size}, size={c_size})."
            ));
        }
        if c_type == RES_TABLE_TYPE_TYPE {
            parse_type_chunk(
                &chunk[pos..pos + c_size],
                c_header_size,
                &type_strings,
                &key_strings,
                global_strings,
                out,
            );
        }
        pos += c_size;
    }
    Ok(())
}

fn parse_type_chunk(
    chunk: &[u8],
    header_size: usize,
    type_strings: &[String],
    key_strings: &[String],
    global_strings: &[String],
    out: &mut HashMap<String, String>,
) {
    if chunk.len() < 20 || header_size < 20 {
        return;
    }
    let type_id = chunk[8] as usize;
    let flags = chunk[9];
    let entry_count = read_u32(chunk, 12).unwrap_or(0) as usize;
    let entries_start = read_u32(chunk, 16).unwrap_or(0) as usize;
    if type_id == 0 || type_strings.get(type_id - 1).map(String::as_str) != Some("raw") {
        return;
    }
    if entries_start > chunk.len() || header_size > chunk.len() {
        return;
    }

    let is_sparse = flags & FLAG_SPARSE != 0;
    let is_offset16 = flags & FLAG_OFFSET16 != 0;

    for i in 0..entry_count {
        let (entry_rel_off, logical_idx) = if is_sparse {
            let base = header_size + i * 4;
            let Some(idx) = read_u16(chunk, base) else { break };
            let Some(off16) = read_u16(chunk, base + 2) else { break };
            ((off16 as usize) * 4, idx as usize)
        } else if is_offset16 {
            let base = header_size + i * 2;
            let Some(off16) = read_u16(chunk, base) else { break };
            if off16 == u16::MAX {
                continue;
            }
            ((off16 as usize) * 4, i)
        } else {
            let base = header_size + i * 4;
            let Some(off32) = read_u32(chunk, base) else { break };
            if off32 == NO_ENTRY {
                continue;
            }
            (off32 as usize, i)
        };
        let _ = logical_idx;
        let Some(entry_off) = entries_start.checked_add(entry_rel_off) else {
            continue;
        };
        // ResTable_entry: size(u16), flags(u16), key.index(u32); simple entry followed by Res_value (8 bytes).
        if entry_off + 16 > chunk.len() {
            continue;
        }
        let entry_size = read_u16(chunk, entry_off).unwrap_or(0) as usize;
        let entry_flags = read_u16(chunk, entry_off + 2).unwrap_or(0);
        // Skip complex/bag entries (FLAG_COMPLEX = 0x0001).
        if entry_flags & 0x0001 != 0 || entry_size < 8 {
            continue;
        }
        let key_idx = read_u32(chunk, entry_off + 4).unwrap_or(u32::MAX) as usize;
        let Some(key_name) = key_strings.get(key_idx) else {
            continue;
        };
        let val_off = entry_off + entry_size;
        if val_off + 8 > chunk.len() {
            continue;
        }
        let val_type = chunk[val_off + 3];
        if val_type != TYPE_STRING {
            continue;
        }
        let val_idx = read_u32(chunk, val_off + 4).unwrap_or(u32::MAX) as usize;
        if let Some(path) = global_strings.get(val_idx) {
            out.entry(key_name.clone()).or_insert_with(|| path.clone());
        }
    }
}

fn parse_string_pool(chunk: &[u8]) -> Option<Vec<String>> {
    let (chunk_type, header_size, chunk_size) = read_chunk_header(chunk, 0)?;
    if chunk_type != RES_STRING_POOL_TYPE || header_size < 28 || chunk_size > chunk.len() {
        return None;
    }
    let string_count = read_u32(chunk, 8)? as usize;
    let flags = read_u32(chunk, 16)?;
    let strings_start = read_u32(chunk, 20)? as usize;
    let is_utf8 = flags & UTF8_FLAG != 0;
    let mut strings = Vec::with_capacity(string_count.min(65536));

    for i in 0..string_count {
        let idx_off = header_size + i * 4;
        let rel = read_u32(chunk, idx_off)? as usize;
        let s_off = strings_start.checked_add(rel)?;
        if s_off >= chunk_size {
            return None;
        }
        let s = if is_utf8 {
            read_pool_utf8(&chunk[..chunk_size], s_off)
        } else {
            read_pool_utf16(&chunk[..chunk_size], s_off)
        };
        strings.push(s.unwrap_or_default());
    }
    Some(strings)
}

fn read_pool_utf8(data: &[u8], mut off: usize) -> Option<String> {
    // First length is UTF-16 char count, second is UTF-8 byte count.
    let (_, step1) = read_len8(data, off)?;
    off += step1;
    let (byte_len, step2) = read_len8(data, off)?;
    off += step2;
    let end = off.checked_add(byte_len)?;
    let bytes = data.get(off..end)?;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

fn read_pool_utf16(data: &[u8], mut off: usize) -> Option<String> {
    let (char_len, step) = read_len16(data, off)?;
    off += step;
    let byte_len = char_len.checked_mul(2)?;
    let end = off.checked_add(byte_len)?;
    let bytes = data.get(off..end)?;
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
    Some(String::from_utf16_lossy(&units))
}

fn read_len8(data: &[u8], off: usize) -> Option<(usize, usize)> {
    let b0 = *data.get(off)?;
    if b0 & 0x80 != 0 {
        let b1 = *data.get(off + 1)?;
        Some((((b0 & 0x7f) as usize) << 8 | b1 as usize, 2))
    } else {
        Some((b0 as usize, 1))
    }
}

fn read_len16(data: &[u8], off: usize) -> Option<(usize, usize)> {
    let u0 = read_u16(data, off)?;
    if u0 & 0x8000 != 0 {
        let u1 = read_u16(data, off + 2)?;
        Some((((u0 & 0x7fff) as usize) << 16 | u1 as usize, 4))
    } else {
        Some((u0 as usize, 2))
    }
}

fn read_chunk_header(data: &[u8], off: usize) -> Option<(u16, usize, usize)> {
    let chunk_type = read_u16(data, off)?;
    let header_size = read_u16(data, off + 2)? as usize;
    let chunk_size = read_u32(data, off + 4)? as usize;
    Some((chunk_type, header_size, chunk_size))
}

fn read_u16(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
