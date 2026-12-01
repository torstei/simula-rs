//! Runs the Portable Simula TestBatch, self-checking programs testing a
//! compiler against the SIMULA Standard, and judges each by what
//! tests/testbatch/status expects of it: a program marked `pass` must pass,
//! one marked `fail` must not, and one marked `ignore` is not run.
//!
//! The programs are not in this repository: tests/testbatch/fetch.sh
//! fetches them into `$SIMC_TESTBATCH`, by default
//! ~/.cache/simula-rs/testbatch-COMMIT.  Without them the test is skipped,
//! unless `SIMC_TESTBATCH` is set.  Each program is copied into a directory
//! of its own and compiled only if the copy matches its checksum in
//! tests/testbatch/SHA256SUMS.
//!
//! What a program needs that the TestBatch lacks is in
//! tests/testbatch/fixtures/NAME: the files there are copied next to it,
//! but for these:
//!
//! - `stdin`, which it reads on standard input;
//! - `expected`, the output it must give, from cim, for a program that
//!   judges no result of its own;
//! - `edits`, its adaptation to simc, which the TestBatch asks for in the
//!   lines it marks NOTE: lines `LINE:FROM-TO TEXT`, each replacing bytes
//!   FROM to TO of line LINE, counted from 1, by TEXT, which may be empty.
//!   The positions hold because the copy matches its checksum;
//! - `failures`, for a program marked `fail`, the error lines it prints,
//!   one each, blanks collapsed: it must print exactly these.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(60);

fn testbatch_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/testbatch")
}

/// Where fetch.sh puts the programs, and whether the caller named it.
fn programs_dir() -> (PathBuf, bool) {
    if let Some(d) = std::env::var_os("SIMC_TESTBATCH").filter(|d| !d.is_empty()) {
        return (PathBuf::from(d), true);
    }
    let commit = std::fs::read_to_string(testbatch_dir().join("COMMIT")).unwrap();
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    (cache.join("simula-rs").join(format!("testbatch-{}", commit.trim())), false)
}

/// A command running the compiled program `exe`, under SIMC_TEST_RUNNER if
/// that is set.
fn runner(exe: &Path) -> Command {
    match std::env::var("SIMC_TEST_RUNNER") {
        Ok(r) if !r.trim().is_empty() => {
            let mut words = r.split_whitespace();
            let mut c = Command::new(words.next().unwrap());
            c.args(words).arg(exe);
            c
        }
        _ => Command::new(exe),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Expect {
    Pass,
    Fail,
    Ignore,
}

struct Expected {
    name: String,
    expect: Expect,
    line: String,
}

fn read_status() -> Vec<Expected> {
    std::fs::read_to_string(testbatch_dir().join("status"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let name = words[0].to_string();
            let expect = match words.get(1) {
                Some(&"pass") => Expect::Pass,
                Some(&"fail") => Expect::Fail,
                Some(&"ignore") => Expect::Ignore,
                _ => panic!("status: {} must be marked pass, fail or ignore", name),
            };
            let has_note = words[2..].iter().any(|w| !w.chars().all(|c| c.is_ascii_digit() || c == '.'));
            assert!(expect == Expect::Pass || has_note, "status: {} is not marked pass, so needs a note saying why", name);
            Expected { name, expect, line: l.to_string() }
        })
        .collect()
}

/// The checksum of each file SHA256SUMS lists, by file name.
fn read_sums() -> HashMap<String, String> {
    std::fs::read_to_string(testbatch_dir().join("SHA256SUMS"))
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(sum, file)| (file.to_string(), sum.to_string()))
        .collect()
}

fn sha256(file: &Path) -> String {
    let out = Command::new("sha256sum").arg(file).output().unwrap();
    assert!(out.status.success(), "sha256sum {} failed", file.display());
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or_default().to_string()
}

/// Removes the work directory when dropped, also while unwinding from a
/// panic.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What running a program gave.
struct Run {
    /// In the terms of the status file.
    outcome: String,
    /// Its output, standard error after standard output.
    printed: String,
    /// Its error lines, blanks collapsed.
    errors: Vec<String>,
}

/// Fixture files the harness reads itself, not copied next to a program.
const HARNESS_FILES: [&str; 4] = ["stdin", "expected", "edits", "failures"];

fn collapse(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of a fixture file, but for blank lines and comments.
fn fixture_lines(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).map(str::to_string).collect())
}

/// Applies `edits` to the program `src`, returning the edited program.
fn apply_edits(src: &[u8], edits: &[String]) -> Result<Vec<u8>, String> {
    let mut lines: Vec<Vec<u8>> = src.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
    let mut parsed = Vec::new();
    for e in edits {
        let (pos, text) = e.split_once(' ').unwrap_or((e, ""));
        let bad = || format!("edits: '{}' is not LINE:FROM-TO TEXT", e);
        let (line, range) = pos.split_once(':').ok_or_else(bad)?;
        let (from, to) = range.split_once('-').ok_or_else(bad)?;
        let [line, from, to]: [usize; 3] = [line, from, to].map(|n| n.parse().unwrap_or(0));
        if line == 0 || from == 0 || to < from || line > lines.len() || to > lines[line - 1].len() {
            return Err(format!("edits: '{}' is outside the program", e));
        }
        parsed.push((line, from, to, text));
    }
    // From the end, so that each position is as in the original.
    parsed.sort_by_key(|&(line, from, _, _)| std::cmp::Reverse((line, from)));
    for w in parsed.windows(2) {
        if w[0].0 == w[1].0 && w[1].2 >= w[0].1 {
            return Err(format!("edits: two edits overlap on line {}", w[0].0));
        }
    }
    for (line, from, to, text) in parsed {
        lines[line - 1].splice(from - 1..to, text.bytes());
    }
    Ok(lines.join(&b'\n'))
}

/// Copies one program into a directory of its own and, if the copy matches
/// `sum`, adapts it, compiles it and runs it there.
fn run_one(src: &Path, sum: &str, work: &Path) -> Result<Run, String> {
    let name = src.file_stem().unwrap().to_string_lossy().into_owned();
    std::fs::create_dir_all(work).unwrap();
    let copy = work.join(src.file_name().unwrap());
    std::fs::copy(src, &copy).unwrap();
    if sha256(&copy) != sum {
        return Err(format!("{}: does not match SHA256SUMS, so was not compiled", name));
    }
    let fixtures = testbatch_dir().join("fixtures").join(&name);
    if let Some(edits) = fixture_lines(&fixtures.join("edits")) {
        let edited = apply_edits(&std::fs::read(&copy).unwrap(), &edits).map_err(|e| format!("{}: {}", name, e))?;
        std::fs::write(&copy, edited).unwrap();
    }
    if let Ok(files) = std::fs::read_dir(&fixtures) {
        for f in files {
            let f = f.unwrap().path();
            let file = f.file_name().unwrap();
            if !HARNESS_FILES.iter().any(|h| file == *h) {
                std::fs::copy(&f, work.join(file)).unwrap();
            }
        }
    }
    let stdin = match std::fs::File::open(fixtures.join("stdin")) {
        Ok(f) => Stdio::from(f),
        Err(_) => Stdio::null(),
    };
    let out = Command::new(env!("CARGO_BIN_EXE_simc"))
        .current_dir(work)
        .arg(src.file_name().unwrap())
        .arg("-o")
        .arg(&name)
        .output()
        .unwrap();
    if !out.status.success() {
        let printed = String::from_utf8_lossy(&out.stderr).into_owned();
        return Ok(Run { outcome: "compile".to_string(), printed, errors: Vec::new() });
    }
    // To files, so that a program filling a pipe cannot outlast the limit.
    let stdout = work.join("stdout");
    let stderr = work.join("stderr");
    let mut child = runner(&work.join(&name))
        .current_dir(work)
        .stdin(stdin)
        .stdout(std::fs::File::create(&stdout).unwrap())
        .stderr(std::fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if start.elapsed() > TIME_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let bytes = std::fs::read(&stdout).unwrap();
    let output = String::from_utf8_lossy(&bytes).into_owned();
    let printed = output.clone() + &String::from_utf8_lossy(&std::fs::read(&stderr).unwrap());
    let errors: Vec<String> = output.lines().filter(|l| is_error_line(l)).map(collapse).collect();
    if let Ok(expected) = std::fs::read(fixtures.join("expected")) {
        let outcome = match status {
            Some(s) if s.success() && bytes == expected => "pass",
            None => "timeout",
            _ => "different",
        };
        return Ok(Run { outcome: outcome.to_string(), printed, errors });
    }
    // simtst00 says so in words of its own.
    let lower = output.to_ascii_lowercase();
    let passed = lower.contains("no errors found") || lower.contains("no significant deviations found");
    let outcome = match status {
        Some(s) if s.success() && passed && errors.is_empty() => "pass".to_string(),
        _ if !errors.is_empty() => format!("reported:{}", errors.len()),
        None => "timeout".to_string(),
        Some(s) if !s.success() => "runtime".to_string(),
        Some(_) => "noverdict".to_string(),
    };
    Ok(Run { outcome, printed, errors })
}

/// Where a program marked `fail` lists the failures it must print, the
/// difference between those and what it printed: the ones it no longer
/// prints, and those it prints anew.
fn failures_differ(name: &str, errors: &[String]) -> Option<String> {
    let path = testbatch_dir().join("fixtures").join(name).join("failures");
    let mut want: Vec<String> = fixture_lines(&path)?.iter().map(|l| collapse(l)).collect();
    let mut got = errors.to_vec();
    want.sort();
    got.sort();
    if want == got {
        return None;
    }
    let gone: Vec<&String> = want.iter().filter(|w| !got.contains(w)).collect();
    let new: Vec<&String> = got.iter().filter(|g| !want.contains(g)).collect();
    let mut msg = String::new();
    for g in gone {
        msg += &format!("  no longer printed; remove it from fixtures/{}/failures: {}\n", name, g);
    }
    for n in new {
        msg += &format!("  printed anew: {}\n", n);
    }
    if msg.is_empty() {
        msg = "  the failures listed are printed a different number of times\n".to_string();
    }
    Some(msg)
}

/// `*** ERROR`, in any case and spacing.
fn is_error_line(line: &str) -> bool {
    line.split_once("***").is_some_and(|(_, rest)| rest.trim_start().to_ascii_lowercase().starts_with("error"))
}

#[test]
fn testbatch_matches_status() {
    let (dir, named) = programs_dir();
    if !dir.is_dir() {
        assert!(!named, "SIMC_TESTBATCH names {}, which does not exist; run tests/testbatch/fetch.sh", dir.display());
        eprintln!("skipping the TestBatch: {} does not exist; tests/testbatch/fetch.sh fetches it", dir.display());
        return;
    }
    let expected = read_status();
    let sums = read_sums();
    let mut listed: Vec<String> = sums.keys().map(|f| f.trim_end_matches(".sim").to_string()).collect();
    let mut in_status: Vec<String> = expected.iter().map(|e| e.name.clone()).collect();
    listed.sort();
    in_status.sort();
    assert_eq!(listed, in_status, "status and SHA256SUMS must list the same programs");

    let work = RemoveOnDrop(std::env::temp_dir().join(format!("simc-testbatch-{}", std::process::id())));
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(e) = expected.get(i) else { break };
                if e.expect == Expect::Ignore {
                    continue;
                }
                let file = format!("{}.sim", e.name);
                let failure = match run_one(&dir.join(&file), &sums[&file], &work.0.join(&e.name)) {
                    Err(msg) => Some(msg),
                    Ok(run) if e.expect == Expect::Pass && run.outcome != "pass" => {
                        Some(format!("{}: marked pass, but now {}\n{}", e.name, run.outcome, run.printed))
                    }
                    Ok(run) if e.expect == Expect::Fail && run.outcome == "pass" => {
                        Some(format!("{}: now passes; mark it pass in tests/testbatch/status\n  {}", e.name, e.line))
                    }
                    Ok(run) if e.expect == Expect::Fail => failures_differ(&e.name, &run.errors)
                        .map(|d| format!("{}: does not fail as fixtures/{}/failures says\n{}", e.name, e.name, d)),
                    Ok(_) => None,
                };
                if let Some(f) = failure {
                    failures.lock().unwrap().push(f);
                }
            });
        }
    });
    drop(work);
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    assert!(failures.is_empty(), "{} of {} TestBatch programs do not do what tests/testbatch/status expects:\n\n{}", failures.len(), expected.len(), failures.join("\n"));
}
