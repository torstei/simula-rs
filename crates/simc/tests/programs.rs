//! Compiles every program in tests/programs with simc, runs it, and compares
//! its output with the `.expected` file produced by cim.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn programs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/programs")
}

#[test]
fn programs_match_cim() {
    let work = std::env::temp_dir().join(format!("simc-tests-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let mut sources: Vec<PathBuf> = std::fs::read_dir(programs_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sim"))
        .collect();
    sources.sort();
    assert!(!sources.is_empty());

    let mut failures = Vec::new();
    for src in &sources {
        let name = src.file_stem().unwrap().to_string_lossy().into_owned();
        let exe = work.join(&name);
        let out = Command::new(env!("CARGO_BIN_EXE_simc")).arg(src).arg("-o").arg(&exe).output().unwrap();
        if !out.status.success() {
            failures.push(format!("{}: compilation failed:\n{}", name, String::from_utf8_lossy(&out.stderr)));
            continue;
        }
        let input = src.with_extension("input");
        let stdin = if input.exists() { Stdio::from(std::fs::File::open(&input).unwrap()) } else { Stdio::null() };
        let run = Command::new(&exe).stdin(stdin).output().unwrap();
        let expected = std::fs::read_to_string(src.with_extension("expected")).unwrap_or_default();
        let actual = String::from_utf8_lossy(&run.stdout);
        if actual != expected {
            failures.push(format!("{}: output differs\n--- expected\n{}--- actual\n{}", name, expected, actual));
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    assert!(failures.is_empty(), "{} of {} programs failed:\n\n{}", failures.len(), sources.len(), failures.join("\n"));
}
