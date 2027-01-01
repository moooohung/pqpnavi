mod common;

use std::io::{Cursor, Write};

use common::{synthetic_dlc, synthetic_mp3, write_zip_bytes};
use navpack::Archive;
use pqpnavi_voice_extract::adb::{
    AdbServerGuard, DeviceFilter, deduplicate_devices, discover_emulator_ports, find_adb_in_install_roots,
    is_complete_dlc_name, is_emulator_serial, mumu_port_from_instance_name, parse_adb_devices,
    parse_mumu_adb_host_port, parse_pm_paths, probe_devices, pull_from_device,
};
use pqpnavi_voice_extract::archive::{DEFAULT_VOICE_ID, MAX_TSV_BYTES, collect_from_paths, is_safe_id};
use pqpnavi_voice_extract::arsc::{parse_raw_resource_paths, parse_raw_resource_paths_checked};
use pqpnavi_voice_extract::gui::{ScanSource, WorkerEvent, run_scan_worker, should_show_adb_missing_notice};
use pqpnavi_voice_extract::output::{WriteStatus, detect_mod_dir, update_voices_tsv, write_file_atomic};
use pqpnavi_voice_extract::write_bundle;
use tempfile::tempdir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Build a synthetic `resources.arsc` with UTF-8 string pools mapping `raw/<key>` -> `<path>`.
fn synthetic_arsc(raw_entries: &[(&str, &str)]) -> Vec<u8> {
    fn make_utf8_pool(strings: &[&str]) -> Vec<u8> {
        let mut str_data = Vec::new();
        let mut offsets = Vec::new();
        for s in strings {
            offsets.push(str_data.len() as u32);
            let len = s.len() as u8;
            str_data.push(len);
            str_data.push(len);
            str_data.extend_from_slice(s.as_bytes());
            str_data.push(0);
        }
        while !str_data.len().is_multiple_of(4) {
            str_data.push(0);
        }
        let header_size = 28u16;
        let strings_start = header_size as usize + offsets.len() * 4;
        let chunk_size = strings_start + str_data.len();
        let mut buf = Vec::with_capacity(chunk_size);
        buf.extend_from_slice(&0x0001u16.to_le_bytes()); // RES_STRING_POOL_TYPE
        buf.extend_from_slice(&header_size.to_le_bytes());
        buf.extend_from_slice(&(chunk_size as u32).to_le_bytes());
        buf.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // styleCount
        buf.extend_from_slice(&(1u32 << 8).to_le_bytes()); // UTF8_FLAG
        buf.extend_from_slice(&(strings_start as u32).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // stylesStart
        for off in offsets {
            buf.extend_from_slice(&off.to_le_bytes());
        }
        buf.extend_from_slice(&str_data);
        buf
    }

    let global_strs: Vec<&str> = raw_entries.iter().map(|(_, p)| *p).collect();
    let key_strs: Vec<&str> = raw_entries.iter().map(|(k, _)| *k).collect();
    let global_pool = make_utf8_pool(&global_strs);
    let type_pool = make_utf8_pool(&["raw"]);
    let key_pool = make_utf8_pool(&key_strs);

    // ResTable_type chunk
    let type_header_size = 20u16;
    let entries_start = type_header_size as usize + raw_entries.len() * 4;
    let mut type_body = Vec::new();
    let mut entry_offs = Vec::new();
    for i in 0..raw_entries.len() {
        entry_offs.push(type_body.len() as u32);
        // ResTable_entry (8 bytes) + Res_value (8 bytes)
        type_body.extend_from_slice(&8u16.to_le_bytes()); // size
        type_body.extend_from_slice(&0u16.to_le_bytes()); // flags
        type_body.extend_from_slice(&(i as u32).to_le_bytes()); // key index
        type_body.extend_from_slice(&8u16.to_le_bytes()); // value size
        type_body.push(0); // res0
        type_body.push(0x03); // TYPE_STRING
        type_body.extend_from_slice(&(i as u32).to_le_bytes()); // global string index
    }
    let type_chunk_size = entries_start + type_body.len();
    let mut type_chunk = Vec::with_capacity(type_chunk_size);
    type_chunk.extend_from_slice(&0x0201u16.to_le_bytes()); // RES_TABLE_TYPE_TYPE
    type_chunk.extend_from_slice(&type_header_size.to_le_bytes());
    type_chunk.extend_from_slice(&(type_chunk_size as u32).to_le_bytes());
    type_chunk.push(1); // id (raw)
    type_chunk.push(0); // flags
    type_chunk.extend_from_slice(&0u16.to_le_bytes()); // reserved
    type_chunk.extend_from_slice(&(raw_entries.len() as u32).to_le_bytes());
    type_chunk.extend_from_slice(&(entries_start as u32).to_le_bytes());
    for off in entry_offs {
        type_chunk.extend_from_slice(&off.to_le_bytes());
    }
    type_chunk.extend_from_slice(&type_body);

    // ResTable_package chunk
    let pkg_header_size = 288u16;
    let type_strings_off = pkg_header_size as u32;
    let key_strings_off = type_strings_off + type_pool.len() as u32;
    let pkg_size = pkg_header_size as usize + type_pool.len() + key_pool.len() + type_chunk.len();
    let mut pkg = vec![0u8; pkg_header_size as usize];
    pkg[0..2].copy_from_slice(&0x0200u16.to_le_bytes()); // RES_TABLE_PACKAGE_TYPE
    pkg[2..4].copy_from_slice(&pkg_header_size.to_le_bytes());
    pkg[4..8].copy_from_slice(&(pkg_size as u32).to_le_bytes());
    pkg[8..12].copy_from_slice(&0x7fu32.to_le_bytes()); // package id
    pkg[268..272].copy_from_slice(&type_strings_off.to_le_bytes());
    pkg[276..280].copy_from_slice(&key_strings_off.to_le_bytes());
    pkg.extend_from_slice(&type_pool);
    pkg.extend_from_slice(&key_pool);
    pkg.extend_from_slice(&type_chunk);

    // ResTable_header
    let table_header_size = 12u16;
    let total_size = table_header_size as usize + global_pool.len() + pkg.len();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&0x0002u16.to_le_bytes()); // RES_TABLE_TYPE
    out.extend_from_slice(&table_header_size.to_le_bytes());
    out.extend_from_slice(&(total_size as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // packageCount
    out.extend_from_slice(&global_pool);
    out.extend_from_slice(&pkg);
    out
}

#[test]
fn extracts_from_obfuscated_apk_using_resources_arsc() {
    let tmp = tempdir().unwrap();
    let dlc = synthetic_dlc(&[(300, synthetic_mp3(1)), (301, synthetic_mp3(2))]);
    let arsc = synthetic_arsc(&[
        ("default_snd", "res/a1.bin"),
        ("snd_0", "res/b0.mp3"),
        ("snd_3", "res/b3.mp3"),
        ("snd_5", "res/b5.mp3"),
    ]);
    let parsed = parse_raw_resource_paths(&arsc);
    assert_eq!(parsed.get("default_snd").map(String::as_str), Some("res/a1.bin"));
    assert_eq!(parsed.get("snd_5").map(String::as_str), Some("res/b5.mp3"));

    let apk_bytes = write_zip_bytes(&[
        ("resources.arsc", arsc),
        ("res/a1.bin", dlc.clone()),
        ("res/b0.mp3", synthetic_mp3(10)),
        ("res/b3.mp3", synthetic_mp3(13)),
        ("res/b5.mp3", synthetic_mp3(15)),
    ]);
    let apk_path = tmp.path().join("base.apk");
    std::fs::write(&apk_path, apk_bytes).unwrap();

    let bundle = collect_from_paths(&[&apk_path]).unwrap();
    assert_eq!(bundle.voices.len(), 1);
    assert!(bundle.voices.contains_key(DEFAULT_VOICE_ID));
    assert_eq!(bundle.effects.len(), 3);
    assert_eq!(bundle.names.get(DEFAULT_VOICE_ID).map(String::as_str), Some("기본음성 (여성, 국문)"));

    let out = tmp.path().join("out");
    let r1 = write_bundle(&bundle, &out, false).unwrap();
    assert_eq!(r1.written_voices, vec![DEFAULT_VOICE_ID]);
    assert_eq!(r1.written_effects.len(), 3);
    assert_eq!(r1.tsv_status, Some(WriteStatus::Written));

    let written_dlc = std::fs::read(out.join("voices").join(format!("{DEFAULT_VOICE_ID}.dlc"))).unwrap();
    assert!(Archive::parse(written_dlc).is_ok());
    assert!(out.join("voices").join("effects").join("snd_0.mp3").is_file());
    assert!(out.join("voices").join("effects").join("snd_3.mp3").is_file());
    assert!(out.join("voices").join("effects").join("snd_5.mp3").is_file());

    // Second run must keep existing files unchanged.
    let r2 = write_bundle(&bundle, &out, false).unwrap();
    assert!(r2.written_voices.is_empty());
    assert!(r2.written_effects.is_empty());
    assert_eq!(r2.skipped_existing_voices, vec![DEFAULT_VOICE_ID]);
    assert_eq!(r2.skipped_existing_effects.len(), 3);
    assert_eq!(r2.tsv_status, None);

    // Overwrite mode replaces files.
    let r3 = write_bundle(&bundle, &out, true).unwrap();
    assert_eq!(r3.overwritten_voices, vec![DEFAULT_VOICE_ID]);
    assert_eq!(r3.overwritten_effects.len(), 3);
}

#[test]
fn extracts_nested_apkm_and_skips_car_and_invalid_dlc() {
    let tmp = tempdir().unwrap();
    let good_dlc = synthetic_dlc(&[(300, synthetic_mp3(3))]);
    let bad_dlc = b"not a valid dlc".to_vec();

    let inner_apk = write_zip_bytes(&[
        ("res/raw/default_snd.dlc", good_dlc.clone()),
        ("res/raw/snd_0.mp3", synthetic_mp3(20)),
        ("res/raw/snd_3.mp3", synthetic_mp3(23)),
        ("res/raw/snd_5.mp3", synthetic_mp3(25)),
        ("KakaoNaviSDK/DlContent/Car/car_01.dlc", good_dlc.clone()),
        ("KakaoNaviSDK/DlContent/corrupt_voice.dlc", bad_dlc),
        ("KakaoNaviSDK/DlContent/sample_voice.dlc", good_dlc),
    ]);
    let apkm_bytes = write_zip_bytes(&[("base.apk", inner_apk)]);
    let apkm_path = tmp.path().join("bundle.apkm");
    std::fs::write(&apkm_path, apkm_bytes).unwrap();

    let bundle = collect_from_paths(&[&apkm_path]).unwrap();
    assert!(bundle.voices.contains_key(DEFAULT_VOICE_ID));
    assert!(bundle.voices.contains_key("sample_voice"));
    assert!(!bundle.voices.contains_key("car_01"));
    assert!(!bundle.voices.contains_key("corrupt_voice"));
    assert_eq!(bundle.effects.len(), 3);
    assert_eq!(bundle.skipped.len(), 1);
}

#[test]
fn parses_adb_outputs_and_detects_mod_dirs() {
    let devices =
        parse_adb_devices("List of devices attached\n* daemon started\nR3CM12345\tdevice\nABC\tunauthorized\n");
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].serial, "R3CM12345");
    assert_eq!(devices[0].state, "device");
    assert_eq!(devices[1].state, "unauthorized");

    let paths =
        parse_pm_paths("package:/data/app/~~abc/base.apk\npackage:/data/app/~~abc/split_config.arm64_v8a.apk\n");
    assert_eq!(paths.len(), 2);

    let tmp = tempdir().unwrap();
    let gta4 = tmp.path().join("gta4");
    std::fs::create_dir_all(gta4.join("plugins")).unwrap();
    std::fs::write(gta4.join("plugins").join("PqpNavi.asi"), b"").unwrap();
    assert_eq!(detect_mod_dir(std::slice::from_ref(&gta4)), Some(gta4.join("plugins").join("PqpNavi")));
    let _ = std::fs::remove_file(gta4.join("plugins").join("PqpNavi.asi"));
    std::fs::write(gta4.join("GTAIV.exe"), b"").unwrap();
    assert_eq!(detect_mod_dir(std::slice::from_ref(&gta4)), Some(gta4.join("plugins").join("PqpNavi")));

    assert!(!is_safe_id("../evil"));
    assert!(!is_safe_id("a/b"));
    assert!(is_safe_id("snd_default_woman_kor"));
    assert!(is_complete_dlc_name("sample.dlc"));
    assert!(!is_complete_dlc_name("sample_info.dlc"));
    assert!(!is_complete_dlc_name("sample_temp.dlc"));
}

#[test]
fn skips_temp_and_info_dlc_and_reports_missing_catalog_voices() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("dl");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("voice_a.dlc"), synthetic_dlc(&[(300, synthetic_mp3(7))])).unwrap();
    std::fs::write(dir.join("voice_b_info.dlc"), b"00000000").unwrap();
    std::fs::write(dir.join("voice_b_temp.dlc"), b"partial").unwrap();
    std::fs::write(dir.join("voices.tsv"), "voice_a\t목소리 A\nvoice_b\t목소리 B\n").unwrap();

    let bundle = collect_from_paths(&[&dir]).unwrap();
    assert_eq!(bundle.voices.len(), 1);
    assert!(bundle.voices.contains_key("voice_a"));
    assert_eq!(bundle.display_label("voice_a"), "목소리 A (voice_a)");
    assert_eq!(bundle.missing_from_catalog(), vec![("voice_b".to_string(), "목소리 B".to_string())]);
}

#[test]
fn pulls_internal_downloaded_voices_from_fake_rooted_emulator() {
    let tmp = tempdir().unwrap();
    let dl_file = tmp.path().join("voice_dl.dlc");
    let dlc_bytes = synthetic_dlc(&[(300, synthetic_mp3(9))]);
    std::fs::write(&dl_file, &dlc_bytes).unwrap();

    // Build a tiny fake adb executable that simulates a rooted emulator with one downloaded voice.
    let fake_src = tmp.path().join("fake_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_adb.exe" } else { "fake_adb" });
    let src = format!(
        r#"use std::env;
use std::io::Write;
fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    let joined = args.join(" ");
    if args == ["devices"] {{
        println!("List of devices attached\n127.0.0.1:7555\tdevice");
    }} else if args.first().map(String::as_str) == Some("connect") {{
        println!("connected to 127.0.0.1:7555");
    }} else if joined.ends_with("shell id") {{
        println!("uid=0(root) gid=0(root)");
    }} else if joined.contains("ls -1 '/data/user/0/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent'") {{
        println!("voice_dl.dlc\nvoice_dl_info.dlc\nvoice_dl_temp.dlc");
    }} else if joined.contains("wc -c") && joined.contains("voice_dl.dlc") {{
        println!("{}");
    }} else if joined.contains("exec-out cat /data/user/0/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent/voice_dl.dlc") {{
        let bytes = std::fs::read({:?}).unwrap();
        std::io::stdout().write_all(&bytes).unwrap();
    }} else {{
        std::process::exit(1);
    }}
}}
"#,
        dlc_bytes.len(),
        dl_file.to_string_lossy().into_owned()
    );
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake adb");

    let staging = tmp.path().join("staging");
    let pulled =
        pull_from_device(&fake_exe, &staging, &["127.0.0.1:7555".to_string()], None, DeviceFilter::Any).unwrap();
    assert!(pulled.used_root);
    assert_eq!(pulled.extra_dlc_files.len(), 1);

    let bundle = collect_from_paths(&pulled.extra_dlc_files).unwrap();
    assert!(bundle.voices.contains_key("voice_dl"));
    assert!(Archive::parse(bundle.voices["voice_dl"].clone()).is_ok());
}

#[test]
fn discovers_adb_and_ports_from_fake_mumu_layout() {
    let tmp = tempdir().unwrap();
    let mumu = tmp.path().join("MuMuPlayer");
    let nx_main = mumu.join("nx_main");
    let nx_dev_shell = mumu.join("nx_device").join("15.0").join("shell");
    std::fs::create_dir_all(&nx_main).unwrap();
    std::fs::create_dir_all(&nx_dev_shell).unwrap();

    // nx_device/<ver>/shell/adb.exe should be found when nx_main/adb.exe is absent.
    let dev_adb = nx_dev_shell.join("adb.exe");
    std::fs::write(&dev_adb, b"").unwrap();
    assert_eq!(find_adb_in_install_roots(std::slice::from_ref(&nx_main)), Some(dev_adb));

    // nx_main/adb.exe takes precedence when present.
    let main_adb = nx_main.join("adb.exe");
    std::fs::write(&main_adb, b"").unwrap();
    assert_eq!(find_adb_in_install_roots(std::slice::from_ref(&mumu)), Some(main_adb));

    // vm_config.json port discovery and instance-name fallback.
    let vm0_cfg = mumu.join("vms").join("MuMuPlayerGlobal-15.0-0").join("configs");
    std::fs::create_dir_all(&vm0_cfg).unwrap();
    std::fs::write(
        vm0_cfg.join("vm_config.json"),
        r#"{ "nat": { "port_forward": { "adb": { "guest_ip": "10.0.2.15", "host_port": "16399" } } } }"#,
    )
    .unwrap();
    let vm2_dir = mumu.join("vms").join("MuMuPlayerGlobal-15.0-2");
    std::fs::create_dir_all(&vm2_dir).unwrap();

    let ports = discover_emulator_ports(std::slice::from_ref(&mumu));
    assert!(ports.contains(&"127.0.0.1:16399".to_string()));
    assert!(ports.contains(&"127.0.0.1:16448".to_string())); // 16384 + 32*2
    assert_eq!(parse_mumu_adb_host_port(r#""adb": {"host_port": "16416"}"#), Some(16416));
    assert_eq!(mumu_port_from_instance_name("MuMuPlayerGlobal-15.0-1"), Some(16416));

    // Missing-adb notice visibility.
    assert!(!should_show_adb_missing_notice(true, false, false));
    assert!(!should_show_adb_missing_notice(false, true, false));
    assert!(!should_show_adb_missing_notice(false, false, true));
    assert!(should_show_adb_missing_notice(false, false, false));
}

#[test]
fn adb_server_guard_only_kills_server_it_started() {
    let tmp = tempdir().unwrap();
    let marker = tmp.path().join("killed.txt");
    let fake_src = tmp.path().join("fake_kill_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_kill_adb.exe" } else { "fake_kill_adb" });
    let src = format!(
        r#"fn main() {{
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["kill-server"] {{
        std::fs::write({:?}, "killed").unwrap();
    }}
}}
"#,
        marker.to_string_lossy().into_owned()
    );
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake kill adb");

    // Pre-existing server must NOT be killed.
    {
        let mut guard = AdbServerGuard::new_with_state(&fake_exe, true);
        guard.mark_invoked();
        assert!(!guard.will_kill_on_drop());
    }
    assert!(!marker.exists());

    // Server not started (not invoked) must NOT be killed.
    {
        let guard = AdbServerGuard::new_with_state(&fake_exe, false);
        assert!(!guard.will_kill_on_drop());
    }
    assert!(!marker.exists());

    // Server started by this tool MUST be killed on drop.
    {
        let mut guard = AdbServerGuard::new_with_state(&fake_exe, false);
        guard.mark_invoked();
        assert!(guard.will_kill_on_drop());
    }
    assert!(marker.exists());
}

#[test]
fn pulls_internal_voices_via_su_with_quoted_remote_command() {
    let tmp = tempdir().unwrap();
    let dl_file = tmp.path().join("voice_su.dlc");
    let dlc_bytes = synthetic_dlc(&[(300, synthetic_mp3(5))]);
    std::fs::write(&dl_file, &dlc_bytes).unwrap();

    let fake_src = tmp.path().join("fake_su_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_su_adb.exe" } else { "fake_su_adb" });
    let src = format!(
        r#"use std::env;
use std::io::Write;
fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["devices"] {{
        println!("List of devices attached\n127.0.0.1:16384\tdevice");
        return;
    }}
    if args.first().map(String::as_str) == Some("connect") {{
        return;
    }}
    if args.len() >= 4 && args[2] == "shell" && args[3] == "id" {{
        println!("uid=2000(shell) gid=2000(shell)");
        return;
    }}
    if args.len() >= 6 && args[2] == "shell" && args[3] == "su" && args[4] == "-c" && args[5] == "id" {{
        println!("uid=0(root) gid=0(root)");
        return;
    }}
    if args.len() >= 4 && (args[2] == "shell" || args[2] == "exec-out") {{
        let joined = args[3..].join(" ");
        if let Some(after_c) = joined.strip_prefix("su -c ") {{
            assert!(
                after_c.starts_with('\'') && after_c.ends_with('\''),
                "unquoted remote su -c command: {{}}",
                joined
            );
            if after_c.contains("ls -1") && after_c.contains("DlContent") {{
                println!("voice_su.dlc");
                return;
            }}
            if after_c.contains("wc -c") && after_c.contains("voice_su.dlc") {{
                println!("{}");
                return;
            }}
            if after_c.contains("cat ") && after_c.contains("voice_su.dlc") {{
                let bytes = std::fs::read({:?}).unwrap();
                std::io::stdout().write_all(&bytes).unwrap();
                return;
            }}
        }}
    }}
    std::process::exit(1);
}}
"#,
        dlc_bytes.len(),
        dl_file.to_string_lossy().into_owned()
    );
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake su adb");

    let staging = tmp.path().join("staging");
    let pulled = pull_from_device(&fake_exe, &staging, &[], Some("127.0.0.1:16384"), DeviceFilter::Any).unwrap();
    assert!(pulled.used_root);
    assert_eq!(pulled.serial, "127.0.0.1:16384");
    assert_eq!(pulled.extra_dlc_files.len(), 1);
    let bundle = collect_from_paths(&pulled.extra_dlc_files).unwrap();
    assert!(bundle.voices.contains_key("voice_su"));
}

#[test]
fn selects_device_by_serial_or_kakaonavi_presence() {
    let tmp = tempdir().unwrap();
    let dl_file = tmp.path().join("voice_b.dlc");
    let dlc_bytes = synthetic_dlc(&[(300, synthetic_mp3(6))]);
    std::fs::write(&dl_file, &dlc_bytes).unwrap();

    let fake_src = tmp.path().join("fake_multi_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_multi_adb.exe" } else { "fake_multi_adb" });
    let src = format!(
        r#"use std::env;
use std::io::Write;
fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["devices"] {{
        println!("List of devices attached\ndev-no-navi\tdevice\ndev-has-navi\tdevice");
        return;
    }}
    let serial = if args.first().map(String::as_str) == Some("-s") {{ args.get(1).map(String::as_str).unwrap_or("") }} else {{ "" }};
    let joined = args.join(" ");
    if joined.contains("pm path com.locnall.KimGiSa") {{
        if serial == "dev-has-navi" {{
            println!("package:/data/app/com.locnall.KimGiSa/base.apk");
        }}
        return;
    }}
    if joined.ends_with("shell id") {{
        println!("uid=0(root) gid=0(root)");
        return;
    }}
    if serial == "dev-has-navi" && joined.contains("ls -1") && joined.contains("/data/user/0/") {{
        println!("voice_b.dlc");
        return;
    }}
    if serial == "dev-has-navi" && joined.contains("wc -c") && joined.contains("voice_b.dlc") {{
        println!("{}");
        return;
    }}
    if serial == "dev-has-navi" && joined.contains("exec-out cat") && joined.contains("voice_b.dlc") {{
        let bytes = std::fs::read({:?}).unwrap();
        std::io::stdout().write_all(&bytes).unwrap();
        return;
    }}
    std::process::exit(1);
}}
"#,
        dlc_bytes.len(),
        dl_file.to_string_lossy().into_owned()
    );
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake multi adb");

    let staging_auto = tmp.path().join("staging_auto");
    let pulled = pull_from_device(&fake_exe, &staging_auto, &[], None, DeviceFilter::Any).unwrap();
    assert_eq!(pulled.serial, "dev-has-navi");
    assert_eq!(pulled.extra_dlc_files.len(), 1);

    let staging_explicit = tmp.path().join("staging_explicit");
    let err =
        pull_from_device(&fake_exe, &staging_explicit, &[], Some("dev-no-navi"), DeviceFilter::Any).err().unwrap();
    assert!(err.contains("dev-no-navi"), "unexpected error: {err}");
}

#[test]
#[ignore]
fn prints_discovered_emulator_roots_and_adb_on_this_pc() {
    let roots = pqpnavi_voice_extract::adb::discover_emulator_roots();
    let adb = pqpnavi_voice_extract::adb::find_adb(None);
    println!("DISCOVERED_ROOTS: {roots:?}");
    println!("DISCOVERED_ADB: {adb:?}");
}

#[test]
fn scan_worker_returns_cancelled_event_and_scans_multiple_files() {
    use std::sync::atomic::AtomicBool;

    let tmp = tempdir().unwrap();
    let a = tmp.path().join("voice_a.dlc");
    let b = tmp.path().join("voice_b.dlc");
    std::fs::write(&a, synthetic_dlc(&[(300, synthetic_mp3(4))])).unwrap();
    std::fs::write(&b, synthetic_dlc(&[(300, synthetic_mp3(5))])).unwrap();

    let cancelled = AtomicBool::new(true);
    let ev = run_scan_worker(ScanSource::LocalPaths(vec![a.clone(), b.clone()]), None, &cancelled);
    assert!(matches!(ev, WorkerEvent::ScanCancelled));

    let not_cancelled = AtomicBool::new(false);
    let ev = run_scan_worker(ScanSource::LocalPaths(vec![a, b]), None, &not_cancelled);
    match ev {
        WorkerEvent::ScanFinished { bundle, .. } => {
            assert!(bundle.voices.contains_key("voice_a"));
            assert!(bundle.voices.contains_key("voice_b"));
        }
        _ => panic!("expected ScanFinished"),
    }
}

#[test]
fn adb_rejects_unsafe_dlc_names_and_falls_back_after_failed_external_pull() {
    let tmp = tempdir().unwrap();
    let dl_file = tmp.path().join("voice_fallback.dlc");
    std::fs::write(&dl_file, synthetic_dlc(&[(300, synthetic_mp3(4))])).unwrap();

    let fake_src = tmp.path().join("fake_fallback_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_fallback_adb.exe" } else { "fake_fallback_adb" });
    let src = format!(
        r#"use std::env;
use std::io::Write;
fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["devices"] {{
        println!("List of devices attached\nemulator-5554\tdevice");
        return;
    }}
    let joined = args.join(" ");
    if joined.ends_with("shell id") {{
        println!("uid=0(root) gid=0(root)");
        return;
    }}
    if joined.contains("shell ls -1 /sdcard/Android/data/com.locnall.KimGiSa/files/KakaoNavi/KakaoNaviSDK/DlContent") {{
        println!("..\\escape.dlc\nvoice_fallback.dlc");
        return;
    }}
    if joined.contains(" pull ") {{
        // Simulate external pull failure (also catches unsafe names if attempted).
        assert!(!joined.contains("escape.dlc"), "unsafe name should never be pulled: {{}}", joined);
        std::process::exit(1);
    }}
    if joined.contains("ls -1") && joined.contains("/data/user/0/") {{
        println!("../evil.dlc\n..\\evil2.dlc\nvoice_fallback.dlc");
        return;
    }}
    if joined.contains("wc -c") && joined.contains("voice_fallback.dlc") {{
        println!("{}");
        return;
    }}
    if joined.contains("exec-out cat") {{
        assert!(!joined.contains("evil"), "unsafe name should never be read: {{}}", joined);
        if joined.contains("voice_fallback.dlc") {{
            let bytes = std::fs::read({:?}).unwrap();
            std::io::stdout().write_all(&bytes).unwrap();
            return;
        }}
    }}
    std::process::exit(1);
}}
"#,
        std::fs::metadata(&dl_file).unwrap().len(),
        dl_file.to_string_lossy().into_owned()
    );
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake fallback adb");

    assert!(is_emulator_serial("emulator-5554"));
    assert!(is_emulator_serial("127.0.0.1:7555"));
    assert!(!is_emulator_serial("R3CM9012345"));
    assert!(!is_emulator_serial("192.168.0.12:5555"));

    let staging = tmp.path().join("staging");
    let pulled = pull_from_device(&fake_exe, &staging, &[], None, DeviceFilter::EmulatorOnly).unwrap();
    assert_eq!(pulled.serial, "emulator-5554");
    assert_eq!(pulled.extra_dlc_files.len(), 1);
    assert_eq!(pulled.extra_dlc_files[0].file_name().unwrap(), "voice_fallback.dlc");

    let err = pull_from_device(&fake_exe, &staging, &[], None, DeviceFilter::PhoneOnly).err().unwrap();
    assert!(err.contains("휴대폰"), "unexpected error: {err}");
}

#[test]
fn arsc_rejects_zero_and_tiny_chunk_sizes_without_looping() {
    // Top-level RES_TABLE_TYPE (0x0002), header_size=12, total_size=20.
    let mut zero_chunk = Vec::new();
    zero_chunk.extend_from_slice(&0x0002u16.to_le_bytes());
    zero_chunk.extend_from_slice(&12u16.to_le_bytes());
    zero_chunk.extend_from_slice(&20u32.to_le_bytes());
    zero_chunk.extend_from_slice(&1u32.to_le_bytes());
    // Child chunk with chunk_size = 0 (would infinite-loop without guard).
    zero_chunk.extend_from_slice(&0x0001u16.to_le_bytes());
    zero_chunk.extend_from_slice(&8u16.to_le_bytes());
    zero_chunk.extend_from_slice(&0u32.to_le_bytes());
    assert!(parse_raw_resource_paths_checked(&zero_chunk).is_err());
    assert!(parse_raw_resource_paths(&zero_chunk).is_empty());

    // Child chunk with header_size = 4 (< 8).
    let mut tiny_header = zero_chunk.clone();
    tiny_header[14..16].copy_from_slice(&4u16.to_le_bytes());
    tiny_header[16..20].copy_from_slice(&8u32.to_le_bytes());
    assert!(parse_raw_resource_paths_checked(&tiny_header).is_err());
}

#[test]
fn archive_rejects_oversized_entry_by_actual_bytes_read() {
    let tmp = tempdir().unwrap();
    let zip_path = tmp.path().join("oversized.zip");
    let buf = Cursor::new(Vec::new());
    let mut zw = ZipWriter::new(buf);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zw.start_file("voices.tsv", opts).unwrap();
    let oversized = vec![b'a'; (MAX_TSV_BYTES as usize) + 1024];
    zw.write_all(&oversized).unwrap();
    let data = zw.finish().unwrap().into_inner();
    std::fs::write(&zip_path, data).unwrap();

    let bundle = collect_from_paths(&[&zip_path]).unwrap();
    assert!(bundle.skipped.iter().any(|s| s.contains("허용 한도")), "expected size limit skip: {:?}", bundle.skipped);
}

#[test]
fn output_preserves_existing_tsv_and_does_not_clobber() {
    use std::collections::BTreeMap;

    let tmp = tempdir().unwrap();
    let tsv_path = tmp.path().join("voices.tsv");
    let original = "# header comment\r\n\r\nvoice_a\t이름 A\r\n";
    std::fs::write(&tsv_path, original).unwrap();

    let mut new_names = BTreeMap::new();
    new_names.insert("voice_a".to_string(), "다른 이름".to_string());
    new_names.insert("voice_b".to_string(), "이름 B".to_string());

    let status = update_voices_tsv(tmp.path(), &new_names, false).unwrap();
    assert_eq!(status, Some(WriteStatus::Overwritten));
    let updated = std::fs::read_to_string(&tsv_path).unwrap();
    assert!(updated.starts_with(original), "existing bytes changed: {updated:?}");
    assert!(updated.ends_with("voice_b\t이름 B\n"), "missing appended row: {updated:?}");

    let target = tmp.path().join("sample.dlc");
    assert_eq!(write_file_atomic(&target, b"first", false).unwrap(), WriteStatus::Written);
    assert_eq!(write_file_atomic(&target, b"second", false).unwrap(), WriteStatus::SkippedExisting);
    assert_eq!(std::fs::read(&target).unwrap(), b"first");
}

#[test]
fn deduplicates_devices_by_boot_id_and_prefers_configured_port() {
    let tmp = tempdir().unwrap();
    let fake_src = tmp.path().join("fake_dedup_adb.rs");
    let fake_exe = tmp.path().join(if cfg!(windows) { "fake_dedup_adb.exe" } else { "fake_dedup_adb" });
    let src = r#"use std::env;
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["devices"] {
        println!("List of devices attached");
        println!("emulator-5554\tdevice");
        println!("127.0.0.1:5555\tdevice");
        println!("127.0.0.1:7555\tdevice");
        println!("127.0.0.1:16384\tdevice");
        println!("192.168.0.10:5555\tdevice");
        println!("PHONEUSB1\tdevice");
        println!("UNREADABLE1\tdevice");
        println!("OFFLINE1\toffline");
        return;
    }
    let joined = args.join(" ");
    if joined.contains("/proc/sys/kernel/random/boot_id") {
        if args[1] == "emulator-5554" || args[1] == "127.0.0.1:5555" || args[1] == "127.0.0.1:7555" || args[1] == "127.0.0.1:16384" {
            println!("11111111-2222-3333-4444-555555555555");
            return;
        }
        if args[1] == "192.168.0.10:5555" || args[1] == "PHONEUSB1" {
            println!("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
            return;
        }
        std::process::exit(1);
    }
    std::process::exit(1);
}
"#;
    std::fs::write(&fake_src, src).unwrap();
    let status = std::process::Command::new("rustc")
        .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
        .status()
        .unwrap();
    assert!(status.success(), "failed to compile fake dedup adb");

    let preferred = vec!["127.0.0.1:16384".to_string(), "127.0.0.1:7555".to_string()];
    let devices = probe_devices(&fake_exe, &[]).unwrap();
    assert_eq!(devices.len(), 4, "expected 1 emu, 1 phone, 1 unreadable, 1 offline: {devices:?}");

    let deduped = deduplicate_devices(
        &fake_exe,
        parse_adb_devices(
            "List of devices attached\nemulator-5554\tdevice\n127.0.0.1:5555\tdevice\n127.0.0.1:7555\tdevice\n127.0.0.1:16384\tdevice\n192.168.0.10:5555\tdevice\nPHONEUSB1\tdevice\nUNREADABLE1\tdevice\nOFFLINE1\toffline\n",
        ),
        &preferred,
    );
    let serials: Vec<&str> = deduped.iter().map(|d| d.serial.as_str()).collect();
    assert_eq!(serials, vec!["127.0.0.1:16384", "PHONEUSB1", "UNREADABLE1", "OFFLINE1"]);
}

#[test]
fn reports_root_manager_notice_when_kernelsu_or_magisk_installed() {
    let tmp = tempdir().unwrap();
    let dummy_dlc = tmp.path().join("sample.dlc");
    std::fs::write(&dummy_dlc, synthetic_dlc(&[(300, synthetic_mp3(7))])).unwrap();

    for (pkg, expected_name) in [("me.weishu.kernelsu", "KernelSU"), ("com.topjohnwu.magisk", "Magisk")] {
        let fake_src = tmp.path().join(format!("fake_mgr_{expected_name}.rs"));
        let fake_exe = tmp.path().join(format!("fake_mgr_{expected_name}{}", if cfg!(windows) { ".exe" } else { "" }));
        let src = format!(
            r#"use std::env;
fn main() {{
    let args: Vec<String> = env::args().skip(1).collect();
    if args == ["devices"] {{
        println!("List of devices attached\n127.0.0.1:16384\tdevice");
        return;
    }}
    let joined = args.join(" ");
    if joined.contains("shell ls -1 /sdcard/") {{
        println!("sample.dlc");
        return;
    }}
    if joined.contains(" pull ") {{
        let dest = args.last().unwrap();
        std::fs::copy({:?}, dest).unwrap();
        return;
    }}
    if joined.contains("shell id") {{
        println!("uid=2000(shell) gid=2000(shell)");
        return;
    }}
    if joined.contains("su -c id") {{
        std::process::exit(1);
    }}
    if joined.contains("pm path {pkg}") {{
        println!("package:/data/app/{pkg}/base.apk");
        return;
    }}
    if joined.contains("pm path com.locnall.KimGiSa") {{
        std::process::exit(1);
    }}
    std::process::exit(1);
}}
"#,
            dummy_dlc.to_string_lossy().into_owned()
        );
        std::fs::write(&fake_src, src).unwrap();
        let status = std::process::Command::new("rustc")
            .args([&fake_src.to_string_lossy(), "-o", &fake_exe.to_string_lossy()])
            .status()
            .unwrap();
        assert!(status.success(), "failed to compile fake mgr adb for {expected_name}");

        let staging = tmp.path().join(format!("staging_{expected_name}"));
        let pulled = pull_from_device(&fake_exe, &staging, &[], None, DeviceFilter::EmulatorOnly).unwrap();
        assert!(!pulled.used_root);
        assert!(
            pulled.notices.iter().any(|n| n.contains(expected_name) && n.contains("com.android.shell")),
            "expected {expected_name} notice, got: {:?}",
            pulled.notices
        );
    }
}
