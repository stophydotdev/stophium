//! Embeds the device records in `devices/`, so every build ships the ones captured so far.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;
use std::{env, fs};

fn main() -> io::Result<()> {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dir = manifest.join("devices");
    let mut records: Vec<PathBuf> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    records.sort();
    let mut code = String::from("/// Every device record that ships, by file name.\n");
    code.push_str("pub(crate) const RECORDS: &[(&str, &str)] = &[\n");
    for record in &records {
        let name = record.file_name().unwrap_or_default().to_string_lossy();
        writeln!(
            code,
            "    ({name:?}, include_str!({:?})),",
            record.display()
        )
        .ok();
    }
    code.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default());
    fs::write(out.join("devices.rs"), code)?;
    writeln!(
        io::stdout().lock(),
        "cargo::rerun-if-changed={}",
        dir.display()
    )
}
