//! The device records that ship with stophium, captured with `chromium/devices/capture.html`
//! and kept in `stophium/devices/`, unpacked into the folder `--os` picks from.

use std::fs;
use std::path::Path;

include!(concat!(env!("OUT_DIR"), "/devices.rs"));

/// Writes each shipped record into `dir` unless it is there as it ships. Records a user
/// captured and saved there stay.
pub(crate) fn unpack(dir: &Path) -> Result<(), String> {
    unpack_records(dir, RECORDS)
}

fn unpack_records(dir: &Path, records: &[(&str, &str)]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", dir.display());
    if !records.is_empty() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    for (name, record) in records {
        let path = dir.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(*record) {
            fs::write(&path, record).map_err(failed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::Value;

    use super::{RECORDS, unpack_records};

    #[test]
    fn every_shipped_record_names_itself_and_the_os_it_was_captured_on() {
        for (name, record) in RECORDS {
            let record: Value = serde_json::from_str(record).unwrap();
            let id = record["id"].as_str().unwrap();
            assert_eq!(Path::new(name).file_stem().unwrap(), id, "{name}");
            let os = record.pointer("/platform/os").and_then(Value::as_str);
            assert!(matches!(os, Some("windows" | "macos" | "linux")), "{name}");
        }
    }

    #[test]
    fn unpacking_writes_shipped_records_and_keeps_the_users_own() {
        let seed = crate::browser::identity::random_seed();
        let dir = std::env::temp_dir().join(format!("stophium-devices-{seed:016x}"));
        let shipped = [(
            "win-a.json",
            r#"{"id":"win-a","platform":{"os":"windows"}}"#,
        )];
        unpack_records(&dir, &shipped).unwrap();
        std::fs::write(dir.join("own.json"), "{}").unwrap();
        std::fs::write(dir.join("win-a.json"), "stale").unwrap();
        unpack_records(&dir, &shipped).unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!([read("win-a.json"), read("own.json")], [shipped[0].1, "{}"]);
        std::fs::remove_dir_all(dir).ok();
    }
}
