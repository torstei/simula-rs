//! Compiles every program in tests/programs with simc, runs it, and compares
//! its output with the `.expected` file produced by cim.  A program with a
//! `.stderr` file must end in a run-time error on the line cim names there;
//! every other program must succeed.
//!
//! `SIMC_TEST_RUNNER`, if set, is a command the programs are run under, such
//! as `qemu-aarch64 -L /usr/aarch64-linux-gnu` together with `CC` naming a
//! cross compiler.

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
        let run = match std::env::var("SIMC_TEST_RUNNER") {
            Ok(r) if !r.trim().is_empty() => {
                let mut words = r.split_whitespace();
                Command::new(words.next().unwrap()).args(words).arg(&exe).stdin(stdin).output().unwrap()
            }
            _ => Command::new(&exe).stdin(stdin).output().unwrap(),
        };
        let expected = std::fs::read_to_string(src.with_extension("expected")).unwrap_or_default();
        let actual = String::from_utf8_lossy(&run.stdout);
        if actual != expected {
            failures.push(format!("{}: output differs\n--- expected\n{}--- actual\n{}", name, expected, actual));
        }
        let stderr = String::from_utf8_lossy(&run.stderr);
        match std::fs::read_to_string(src.with_extension("stderr")) {
            Ok(cim) => {
                let want = error_line(&cim);
                assert!(want.is_some(), "{}.stderr names no line", name);
                if run.status.success() || error_line(&stderr) != want {
                    failures.push(format!("{}: expected a run-time error like\n{}got\n{}", name, cim, stderr));
                }
            }
            Err(_) => {
                if !run.status.success() {
                    failures.push(format!("{}: failed with {}\n{}", name, run.status, stderr));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    assert!(failures.is_empty(), "{} of {} programs failed:\n\n{}", failures.len(), sources.len(), failures.join("\n"));
}

/// The line a run-time error names: `"f.sim", line N: ...` from cim, or
/// `f.sim:N: ...` from simc.
fn error_line(stderr: &str) -> Option<u32> {
    let rest = match stderr.find(", line ") {
        Some(i) => &stderr[i + 7..],
        None => &stderr[stderr.find(".sim:")? + 5..],
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}
