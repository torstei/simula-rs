//! simc: compiles a Simula program to a native executable through C.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The system classes SIMSET and SIMULATION, written in Simula.
const LIBRARY: &str = include_str!("../../../runtime/library.sim");

/// Where the library's spans start, apart from the program's.
const LIBRARY_BASE: u32 = 1 << 31;

/// Whether the program names a system class, as a word in any case.  A
/// mention in a comment or string only costs compiling the library.
fn uses_library(text: &[u8]) -> bool {
    let lower: Vec<u8> = text.iter().map(|b| b.to_ascii_lowercase()).collect();
    let word = |b: Option<&u8>| b.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_');
    ["simset", "simulation"].iter().any(|name| {
        let n = name.as_bytes();
        lower.windows(n.len()).enumerate().any(|(i, w)| w == n && !word(i.checked_sub(1).map(|j| &lower[j])) && !word(lower.get(i + n.len())))
    })
}

/// The runtime, written next to the generated C and compiled with it.
const RUNTIME: &[(&str, &str)] = &[
    ("simrt.h", include_str!("../../../runtime/simrt.h")),
    ("simrt.c", include_str!("../../../runtime/simrt.c")),
    ("simrt-int.h", include_str!("../../../runtime/simrt-int.h")),
    ("gc.c", include_str!("../../../runtime/gc.c")),
    ("switch.S", include_str!("../../../runtime/switch.S")),
    ("switch-x86_64.S", include_str!("../../../runtime/switch-x86_64.S")),
    ("switch-aarch64.S", include_str!("../../../runtime/switch-aarch64.S")),
];

const USAGE: &str = "\
usage: simc [options] file.sim

options:
  -o FILE        name of the output (default: the source name without .sim)
  -S, --emit-c   write the generated C and stop
  --emit-sir     write the intermediate form and stop
  --no-line      leave out #line directives
  --cc CC        C compiler to use (default: $CC, or cc)
  -g             pass -g to the C compiler
  -O LEVEL       optimisation level for the C compiler (default: 1)
  --keep-c       keep the generated C file next to the output
  -h, --help     show this help
";

struct Opts {
    input: PathBuf,
    output: Option<PathBuf>,
    emit_c: bool,
    emit_sir: bool,
    line_directives: bool,
    cc: String,
    debug: bool,
    opt: String,
    keep_c: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let mut input = None;
    let mut o = Opts {
        input: PathBuf::new(),
        output: None,
        emit_c: false,
        emit_sir: false,
        line_directives: true,
        cc: std::env::var("CC").unwrap_or_else(|_| "cc".into()),
        debug: false,
        opt: "1".into(),
        keep_c: false,
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "-o" => o.output = Some(args.next().ok_or("-o needs a file name")?.into()),
            "-S" | "--emit-c" => o.emit_c = true,
            "--emit-sir" => o.emit_sir = true,
            "--no-line" => o.line_directives = false,
            "--cc" => o.cc = args.next().ok_or("--cc needs a compiler")?,
            "-g" => o.debug = true,
            "-O" => o.opt = args.next().ok_or("-O needs a level")?,
            s if s.starts_with("-O") => o.opt = s[2..].to_string(),
            "--keep-c" => o.keep_c = true,
            "-h" | "--help" => {
                print!("{}", USAGE);
                std::process::exit(0);
            }
            s if s.starts_with('-') && s != "-" => return Err(format!("unknown option '{}'", s)),
            _ => {
                if input.replace(PathBuf::from(&a)).is_some() {
                    return Err("only one source file may be given".into());
                }
            }
        }
    }
    o.input = input.ok_or("no source file given")?;
    Ok(o)
}

/// A C identifier from the source file's name.
fn module_name(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "prog".into());
    let mut s: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, 'm');
    }
    s
}

fn write_out(path: Option<&Path>, text: &str) -> Result<(), String> {
    match path {
        None => {
            print!("{}", text);
            Ok(())
        }
        Some(p) if p == Path::new("-") => {
            print!("{}", text);
            Ok(())
        }
        Some(p) => std::fs::write(p, text).map_err(|e| format!("cannot write {}: {}", p.display(), e)),
    }
}

fn run() -> Result<(), String> {
    let o = parse_args().map_err(|e| format!("{}\n{}", e, USAGE))?;
    let file = simc_syntax::SourceFile::read(&o.input).map_err(|e| format!("cannot read {}: {}", o.input.display(), e))?;
    let prog = simc_syntax::parse(&file).map_err(|d| d.render(&file))?;
    let lib_file = simc_syntax::SourceFile::with_base("library.sim", LIBRARY.as_bytes().to_vec(), LIBRARY_BASE);
    let library = if uses_library(&file.text) {
        Some(simc_syntax::parse(&lib_file).map_err(|d| d.render(&lib_file))?)
    } else {
        None
    };
    let hir = simc_sema::check(&prog, library.as_ref()).map_err(|d| d.render_in(&[&file, &lib_file]))?;
    let module = module_name(&o.input);
    let sir = simc_sir::lower(&hir, &module, &file);
    if o.emit_sir {
        return write_out(o.output.as_deref(), &simc_sir::print::print(&sir));
    }
    let c = simc_backend_c::emit(&sir, &simc_backend_c::Options { line_directives: o.line_directives });
    if o.emit_c {
        return write_out(o.output.as_deref(), &c);
    }

    let output = o.output.clone().unwrap_or_else(|| o.input.with_extension(""));
    let dir = std::env::temp_dir().join(format!(
        "simc-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
    let result = (|| {
        let c_path = dir.join(format!("{}.c", module));
        // The runtime in a directory of its own, clear of the program's name.
        let rt = dir.join("runtime");
        std::fs::create_dir(&rt).map_err(|e| e.to_string())?;
        std::fs::write(&c_path, &c).map_err(|e| e.to_string())?;
        for (name, text) in RUNTIME {
            std::fs::write(rt.join(name), text).map_err(|e| e.to_string())?;
        }
        if o.keep_c {
            std::fs::write(output.with_extension("c"), &c).map_err(|e| e.to_string())?;
        }
        let mut cmd = Command::new(&o.cc);
        cmd.arg("-std=gnu11").arg(format!("-O{}", o.opt)).arg("-I").arg(&rt);
        if o.debug {
            cmd.arg("-g");
        }
        cmd.arg("-o").arg(&output).arg(&c_path).arg(rt.join("simrt.c")).arg(rt.join("gc.c")).arg(rt.join("switch.S")).arg("-lm");
        let status = cmd.status().map_err(|e| format!("cannot run {}: {}", o.cc, e))?;
        if !status.success() {
            return Err(format!("{} failed on the generated C", o.cc));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprint!("{}", e);
            if !e.ends_with('\n') {
                eprintln!();
            }
            ExitCode::FAILURE
        }
    }
}
