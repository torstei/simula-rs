//! Compiles every program in tests/programs with simc, runs it, and compares
//! its output with the `.expected` file produced by cim.  A program reads
//! `NAME.input` on standard input, gets the lines of `NAME.args` as
//! arguments, and runs with the `NAME=VALUE` lines of `NAME.env` added to
//! its environment, where those exist.  A program with a
//! `.stderr` file must end in a run-time error on the line cim names there;
//! every other program must succeed.
//!
//! `SIMC_TEST_RUNNER`, if set, is a command the programs are run under, such
//! as `qemu-aarch64 -L /usr/aarch64-linux-gnu` together with `CC` naming a
//! cross compiler.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        // NAME.args gives the program's arguments, one per line.
        let args: Vec<String> = std::fs::read_to_string(src.with_extension("args"))
            .map(|t| t.lines().map(String::from).collect())
            .unwrap_or_default();
        let vars: Vec<(String, String)> = std::fs::read_to_string(src.with_extension("env"))
            .map(|t| t.lines().filter_map(|l| l.split_once('=')).map(|(n, v)| (n.to_string(), v.to_string())).collect())
            .unwrap_or_default();
        // In the scratch directory, where files the program writes go.
        let run = runner(&exe).args(&args).envs(vars).current_dir(&work).stdin(stdin).output().unwrap();
        // Bytes: a text cut in the middle of a UTF-8 character is not UTF-8.
        let expected = std::fs::read(src.with_extension("expected")).unwrap_or_default();
        if run.stdout != expected {
            let (expected, actual) = (String::from_utf8_lossy(&expected), String::from_utf8_lossy(&run.stdout));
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

/// Each program in tests/errors must fail to compile with the error its
/// first line describes: `! error on line N: TEXT;`, TEXT being part of
/// the message.
#[test]
fn errors_are_reported() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/errors");
    let mut sources: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sim"))
        .collect();
    sources.sort();
    assert!(!sources.is_empty());
    let mut failures = Vec::new();
    for src in &sources {
        let name = src.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(src).unwrap();
        let first = text.lines().next().unwrap_or("");
        let spec = first.strip_prefix("! error on line ").and_then(|r| r.strip_suffix(';')).and_then(|r| r.split_once(": "));
        let Some((line, message)) = spec else {
            failures.push(format!("{}: the first line does not say which error to expect", name));
            continue;
        };
        let out = Command::new(env!("CARGO_BIN_EXE_simc")).arg(src).arg("-S").arg("-o").arg("-").output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        let at = format!("{}.sim:{}:", name, line);
        if out.status.success() || !stderr.contains(&at) || !stderr.contains(message) {
            failures.push(format!("{}: expected line {}: {}\ngot:\n{}", name, line, message, stderr));
        }
    }
    assert!(failures.is_empty(), "{} of {} programs failed:\n\n{}", failures.len(), sources.len(), failures.join("\n"));
}

/// Copies the files of a directory into a fresh one, for building in.
fn copy_case(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let p = e.unwrap().path();
        if p.is_file() {
            std::fs::copy(&p, to.join(p.file_name().unwrap())).unwrap();
        }
    }
}

fn simc(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_simc")).current_dir(dir).args(args).output().unwrap()
}

/// Each directory in tests/modules holds modules, compiled with -c in the
/// order its `modules` file gives, and a program `main.sim` importing them,
/// linked with the directory's C files, which must print `main.expected`,
/// and `main.stderr` on standard error where that exists.  Without
/// `main.sim`, the program is the C files, linked with the modules' objects.
#[test]
fn modules_match_cim() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/modules");
    let work = std::env::temp_dir().join(format!("simc-modules-{}", std::process::id()));
    let mut cases: Vec<PathBuf> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    cases.sort();
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in &cases {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let dir = work.join(&name);
        copy_case(case, &dir);
        let order = std::fs::read_to_string(case.join("modules")).unwrap();
        let mut ok = true;
        for m in order.split_whitespace() {
            let out = simc(&dir, &["-c", &format!("{}.sim", m)]);
            if !out.status.success() {
                failures.push(format!("{}: compiling {} failed:\n{}", name, m, String::from_utf8_lossy(&out.stderr)));
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let mut c_files: Vec<String> = std::fs::read_dir(case)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".c"))
            .collect();
        c_files.sort();
        let objects: Vec<String> = order.split_whitespace().map(|m| format!("{}.o", m)).collect();
        let mut args = vec!["-o", "main"];
        if case.join("main.sim").exists() {
            args.insert(0, "main.sim");
        } else {
            args.extend(objects.iter().map(String::as_str));
        }
        args.extend(c_files.iter().map(String::as_str));
        let out = simc(&dir, &args);
        if !out.status.success() {
            failures.push(format!("{}: compiling main failed:\n{}", name, String::from_utf8_lossy(&out.stderr)));
            continue;
        }
        let run = runner(&dir.join("main")).current_dir(&dir).output().unwrap();
        let expected = std::fs::read(case.join("main.expected")).unwrap_or_default();
        if run.stdout != expected || !run.status.success() {
            let (expected, actual) = (String::from_utf8_lossy(&expected), String::from_utf8_lossy(&run.stdout));
            failures.push(format!("{}: output differs\n--- expected\n{}--- actual\n{}{}", name, expected, actual, String::from_utf8_lossy(&run.stderr)));
        }
        if let Ok(expected) = std::fs::read_to_string(case.join("main.stderr")) {
            let actual = String::from_utf8_lossy(&run.stderr);
            if actual != expected {
                failures.push(format!("{}: standard error differs\n--- expected\n{}--- actual\n{}", name, expected, actual));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    assert!(failures.is_empty(), "{} of {} cases failed:\n\n{}", failures.len(), cases.len(), failures.join("\n"));
}

/// Modules built as shared objects (`-shared` registers them) join the registry when
/// they are loaded: runtimes already running and started later, on any
/// thread, find their names, unless they are given a provider of their own.
/// tests/registry/host.c loads them and must print `host.expected`.
#[test]
fn module_registry() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    let dir = std::env::temp_dir().join(format!("simc-registry-{}", std::process::id()));
    copy_case(&tests.join("registry"), &dir);
    for m in ["zoo", "vectors"] {
        std::fs::copy(tests.join("modules/lookup-c").join(format!("{}.sim", m)), dir.join(format!("{}.sim", m))).unwrap();
    }
    let ok = |out: std::process::Output, what: &str| {
        assert!(out.status.success(), "{} failed:\n{}", what, String::from_utf8_lossy(&out.stderr));
    };
    for m in ["zoo", "vectors"] {
        ok(simc(&dir, &["-shared", &format!("{}.sim", m), "-o", &format!("{}.so", m)]), m);
    }
    ok(simc(&dir, &["-o", "host", "host.c", "-rdynamic", "-ldl"]), "linking the host");
    let run = runner(&dir.join("host")).current_dir(&dir).output().unwrap();
    let expected = std::fs::read_to_string(tests.join("registry/host.expected")).unwrap();
    let actual = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && actual == expected, "output differs\n--- expected\n{}--- actual\n{}{}", expected, actual, String::from_utf8_lossy(&run.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A module built with `-shared` is a shared object that a program importing
/// the module links in place of an object file, also when it imports another
/// shared module and when the libraries have been moved from where they were
/// built; the program prints what it does when the modules are linked as
/// object files.
#[test]
fn shared_modules() {
    let case = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/modules/shapes");
    let dir = std::env::temp_dir().join(format!("simc-shared-{}", std::process::id()));
    copy_case(&case, &dir);
    std::fs::create_dir_all(dir.join("build")).unwrap();
    std::fs::create_dir_all(dir.join("installed")).unwrap();
    let ok = |out: std::process::Output, what: &str| {
        assert!(out.status.success(), "{} failed:\n{}", what, String::from_utf8_lossy(&out.stderr));
    };
    ok(simc(&dir, &["-shared", "shapes.sim", "-J", "build", "-o", "build/libshapes.so"]), "shapes");
    ok(simc(&dir, &["-shared", "more.sim", "-I", "build", "-J", "build", "-o", "build/libmore.so"]), "more");
    for f in ["libshapes.so", "libmore.so", "shapes.simi", "more.simi"] {
        std::fs::rename(dir.join("build").join(f), dir.join("installed").join(f)).unwrap();
    }
    std::fs::remove_dir_all(dir.join("build")).unwrap();
    ok(simc(&dir, &["main.sim", "-I", "installed", "-o", "main", "-Wl,-rpath,$ORIGIN/installed"]), "linking the program");
    let run = runner(&dir.join("main")).current_dir(&dir).output().unwrap();
    let expected = std::fs::read_to_string(case.join("main.expected")).unwrap();
    let actual = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && actual == expected, "output differs\n--- expected\n{}--- actual\n{}{}", expected, actual, String::from_utf8_lossy(&run.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A typed external declaration must match the type of the procedure the
/// module declares, and name a procedure.
#[test]
fn external_types_are_checked() {
    let case = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/modules/typed-external");
    let dir = std::env::temp_dir().join(format!("simc-external-types-{}", std::process::id()));
    copy_case(&case, &dir);
    let out = simc(&dir, &["-c", "twice.sim"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let cases = [
        ("real procedure twice", "does not have the type its external declaration gives it"),
        ("procedure twice", ""),
        ("integer procedure other", "declares no other"),
    ];
    for (decl, message) in cases {
        std::fs::write(dir.join("bad.sim"), format!("begin\n   external {} = \"twice.sim\";\nend\n", decl)).unwrap();
        let out = simc(&dir, &["bad.sim", "-S", "-o", "-"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if message.is_empty() {
            assert!(out.status.success(), "{}: {}", decl, stderr);
        } else {
            assert!(!out.status.success() && stderr.contains(message), "{}: {}", decl, stderr);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The driver's handling of interfaces: written with -J and found with
/// -I, left alone when unchanged, written alone with --interface-only, and
/// a module compiled against an older version of another found out.
#[test]
fn interfaces() {
    let case = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/modules/shapes");
    let dir = std::env::temp_dir().join(format!("simc-interfaces-{}", std::process::id()));
    copy_case(&case, &dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    let ok = |out: std::process::Output| {
        assert!(out.status.success(), "simc failed:\n{}", String::from_utf8_lossy(&out.stderr));
    };

    ok(simc(&dir, &["--interface-only", "shapes.sim", "-J", "lib"]));
    assert!(dir.join("lib/shapes.simi").is_file() && !dir.join("shapes.o").exists());

    ok(simc(&dir, &["-c", "shapes.sim", "-J", "lib", "-o", "lib/shapes.o"]));
    ok(simc(&dir, &["-c", "more.sim", "-I", "lib", "-J", "lib", "-o", "lib/more.o"]));
    ok(simc(&dir, &["main.sim", "-I", "lib", "-o", "main"]));
    let run = runner(&dir.join("main")).output().unwrap();
    let expected = std::fs::read_to_string(case.join("main.expected")).unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), expected);

    // Compiling an unchanged module leaves its interface as it was.
    let before = std::fs::metadata(dir.join("lib/shapes.simi")).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    ok(simc(&dir, &["-c", "shapes.sim", "-J", "lib", "-o", "lib/shapes.o"]));
    let after = std::fs::metadata(dir.join("lib/shapes.simi")).unwrap().modified().unwrap();
    assert_eq!(before, after, "an unchanged interface was rewritten");

    // A changed module makes those compiled against it out of date.
    let mut src = std::fs::read_to_string(dir.join("shapes.sim")).unwrap();
    src.push_str("\nprocedure added; ;\n");
    std::fs::write(dir.join("shapes.sim"), src).unwrap();
    ok(simc(&dir, &["-c", "shapes.sim", "-J", "lib", "-o", "lib/shapes.o"]));
    let out = simc(&dir, &["main.sim", "-I", "lib", "-o", "main"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && stderr.contains("module shapes has changed since more was compiled"), "{}", stderr);

    let _ = std::fs::remove_dir_all(&dir);
}
