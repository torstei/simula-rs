//! simc: compiles a Simula program to a native executable through C, or a
//! module to an object file and an interface for others to import.

mod interface;

use interface::{FileLoader, Interface, BUILT_IN};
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
    ("cim-callback.h", include_str!("../../../runtime/cim-callback.h")),
    ("sim-lookup.h", include_str!("../../../runtime/sim-lookup.h")),
    ("lookup.c", include_str!("../../../runtime/lookup.c")),
    ("gc.c", include_str!("../../../runtime/gc.c")),
    ("switch.S", include_str!("../../../runtime/switch.S")),
    ("switch-x86_64.S", include_str!("../../../runtime/switch-x86_64.S")),
    ("switch-aarch64.S", include_str!("../../../runtime/switch-aarch64.S")),
];

const USAGE: &str = "\
usage: simc [options] file.sim [file.o ...]
       simc [options] file.o ...

Compiles a program and links it, with the modules it imports and any
object files and libraries given; compiles a module to an object file and
an interface (.simi); or links object files.

options:
  -o FILE        name of the output (default: the source name without .sim,
                 or with .o for -c)
  -c             compile only, to an object file; a module is always
                 compiled this way, and also gets its interface
  -I DIR         look for the interfaces of imported modules in DIR (after
                 the current directory; may be repeated)
  -J DIR, --interface-dir DIR
                 write a module's interface in DIR (default: next to its
                 object file)
  --interface-only
                 check a module and write only its interface
  -l LIB, -L DIR passed on to the linker
  --write-headers DIR
                 write simc's C headers (simrt.h, cim-callback.h, sim-lookup.h) into DIR,
                 for compiling C code that calls back into Simula, and stop
  -S, --emit-c   write the generated C and stop
  --emit-sir     write the intermediate form and stop
  --no-line      leave out #line directives
  --register     make a module register itself with the runtime's registry
                 when its object is loaded, so that runtimes started
                 afterwards find its names (see sim-lookup.h)
  -fPIC          compile position-independent code, for objects that go
                 into a shared object
  -shared        compile a module to a shared object (lib<module>.so unless
                 -o names it) that registers itself when loaded, as --register
                 and -fPIC; a program importing the module links the shared
                 object in place of an object file
  -Wl,OPTION     passed on to the linker, as -Wl,-rpath,DIR to find a shared
                 object when the program runs
  -rdynamic      export the runtime's symbols from the program, for shared
                 objects it loads
  --backend B    generate code through C (c, the default) or libgccjit
                 (gccjit, when simc is built with it); $SIMC_BACKEND sets
                 the default
  --cc CC        C compiler to use (default: $CC, or cc)
  -g             pass -g to the C compiler
  -O LEVEL       optimisation level for the C compiler (default: 1)
  --keep-c       keep the generated C file next to the output
  -h, --help     show this help
";

struct Opts {
    input: Option<PathBuf>,
    /// Object files, libraries and C files to link with.
    link: Vec<String>,
    output: Option<PathBuf>,
    compile_only: bool,
    interface_only: bool,
    search: Vec<PathBuf>,
    interface_dir: Option<PathBuf>,
    emit_c: bool,
    emit_sir: bool,
    line_directives: bool,
    cc: String,
    debug: bool,
    opt: String,
    keep_c: bool,
    gccjit: bool,
    register: bool,
    pic: bool,
    shared: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let mut o = Opts {
        input: None,
        link: Vec::new(),
        output: None,
        compile_only: false,
        interface_only: false,
        search: vec![PathBuf::from(".")],
        interface_dir: None,
        emit_c: false,
        emit_sir: false,
        line_directives: true,
        cc: std::env::var("CC").unwrap_or_else(|_| "cc".into()),
        debug: false,
        opt: "1".into(),
        keep_c: false,
        gccjit: false,
        register: false,
        pic: false,
        shared: false,
    };
    let mut backend = std::env::var("SIMC_BACKEND").unwrap_or_default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-o" => o.output = Some(args.next().ok_or("-o needs a file name")?.into()),
            "-c" => o.compile_only = true,
            "--backend" => backend = args.next().ok_or("--backend needs c or gccjit")?,
            "--interface-only" => o.interface_only = true,
            "--write-headers" => {
                let dir = PathBuf::from(args.next().ok_or("--write-headers needs a directory")?);
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
                for name in ["simrt.h", "cim-callback.h", "sim-lookup.h"] {
                    let text = RUNTIME.iter().find(|(n, _)| *n == name).unwrap().1;
                    let path = dir.join(name);
                    if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
                        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
                    }
                }
                std::process::exit(0);
            }
            "-I" => o.search.push(args.next().ok_or("-I needs a directory")?.into()),
            s if s.starts_with("-I") => o.search.push(s[2..].into()),
            "-J" | "--interface-dir" => o.interface_dir = Some(args.next().ok_or("-J needs a directory")?.into()),
            "-l" | "-L" => {
                let v = args.next().ok_or_else(|| format!("{} needs an argument", a))?;
                o.link.push(format!("{}{}", a, v));
            }
            s if s.starts_with("-l") || s.starts_with("-L") => o.link.push(s.to_string()),
            "-S" | "--emit-c" => o.emit_c = true,
            "--emit-sir" => o.emit_sir = true,
            "--no-line" => o.line_directives = false,
            "--register" => o.register = true,
            "-fPIC" => o.pic = true,
            "-shared" => {
                o.shared = true;
                o.register = true;
                o.pic = true;
            }
            "-rdynamic" => o.link.push(a),
            s if s.starts_with("-Wl,") => o.link.push(a),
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
            s if Path::new(s).extension().is_none_or(|e| e == "sim") => {
                // As in cim, a name without extension stands for NAME.sim.
                let mut p = PathBuf::from(s);
                if p.extension().is_none() && !p.is_file() {
                    p.set_extension("sim");
                }
                if o.input.replace(p).is_some() {
                    return Err("only one Simula source file may be given".into());
                }
            }
            _ => o.link.push(a),
        }
    }
    if o.input.is_none() && o.link.is_empty() {
        return Err("no source file given".into());
    }
    o.gccjit = match backend.as_str() {
        "" | "c" => false,
        "gccjit" if cfg!(feature = "gccjit") => true,
        "gccjit" => return Err("this simc is built without the libgccjit backend".into()),
        b => return Err(format!("no backend {}; there are c and gccjit", b)),
    };
    Ok(o)
}

/// A C identifier from the source file's name: the module's name, the
/// prefix of its symbols, and the name of its interface file.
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

/// A scratch directory holding the runtime, removed when dropped.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> Result<Scratch, String> {
        let dir = std::env::temp_dir().join(format!(
            "simc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        // The runtime in a directory of its own, clear of the program's name.
        let rt = dir.join("runtime");
        std::fs::create_dir_all(&rt).map_err(|e| format!("cannot create {}: {}", rt.display(), e))?;
        for (name, text) in RUNTIME {
            std::fs::write(rt.join(name), text).map_err(|e| e.to_string())?;
        }
        Ok(Scratch { dir })
    }

    fn runtime(&self) -> PathBuf {
        self.dir.join("runtime")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn cc_command(o: &Opts, scratch: &Scratch) -> Command {
    let mut cmd = Command::new(&o.cc);
    // Each function and datum in a section of its own, so that the linker
    // drops what nothing reaches: the descriptions of modules no host adds.
    cmd.arg("-std=gnu11").arg(format!("-O{}", o.opt)).arg("-ffunction-sections").arg("-fdata-sections").arg("-I").arg(scratch.runtime());
    if o.pic {
        cmd.arg("-fPIC");
    }
    if o.debug {
        cmd.arg("-g");
    }
    cmd
}

fn run_cc(o: &Opts, mut cmd: Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("cannot run {}: {}", o.cc, e))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} failed on the generated C", o.cc))
    }
}

/// A built-in module, lowered.
fn built_in_sir(name: &str, file_name: &str, source: &str) -> Result<simc_sir::Module, String> {
    let file = simc_syntax::SourceFile::new(file_name, source.as_bytes().to_vec());
    let unit = simc_syntax::parse_unit(&file).map_err(|d| d.render(&file))?;
    let simc_syntax::ast::Unit::Module(m) = unit else { unreachable!("a built-in module is a module") };
    let mut loader = FileLoader::new(Vec::new());
    let hir = simc_sema::check(simc_sema::Source::Module(&m), name, None, &mut loader).map_err(|d| {
        let mut files = vec![&file];
        files.extend(loader.files.iter());
        d.render_in(&files)
    })?;
    Ok(simc_sir::lower(&hir, name, &file))
}

/// Compiles a module to an object file through libgccjit.
#[cfg(feature = "gccjit")]
fn gccjit_object(o: &Opts, sir: &simc_sir::Module, object: &Path) -> Result<(), String> {
    let opts = simc_backend_gccjit::Options { opt_level: o.opt.parse().unwrap_or(2), debug: o.debug, register: o.register };
    simc_backend_gccjit::compile(sir, &opts, object)
}

#[cfg(not(feature = "gccjit"))]
fn gccjit_object(_: &Opts, _: &simc_sir::Module, _: &Path) -> Result<(), String> {
    unreachable!("the option is refused without the feature")
}

/// Links `inputs` with the runtime and the environment into an executable.
fn link(o: &Opts, scratch: &Scratch, inputs: &[PathBuf], output: &Path) -> Result<(), String> {
    let rt = scratch.runtime();
    let mut built_in = Vec::new();
    for (name, file_name, source) in BUILT_IN {
        let sir = built_in_sir(name, file_name, source)?;
        let path = if o.gccjit {
            let path = rt.join(format!("{}.o", name));
            gccjit_object(o, &sir, &path)?;
            path
        } else {
            let path = rt.join(format!("{}.c", name));
            std::fs::write(&path, simc_backend_c::emit(&sir, &simc_backend_c::Options { line_directives: false, register: o.register })).map_err(|e| e.to_string())?;
            path
        };
        built_in.push(path);
    }
    let mut cmd = cc_command(o, scratch);
    cmd.arg("-pthread").arg("-Wl,--gc-sections").arg("-o").arg(output).args(inputs).args(&built_in).arg(rt.join("simrt.c")).arg(rt.join("gc.c")).arg(rt.join("lookup.c")).arg(rt.join("switch.S"));
    cmd.args(&o.link).arg("-lm");
    run_cc(o, cmd)
}

fn run() -> Result<(), String> {
    let o = parse_args().map_err(|e| format!("{}\n{}", e, USAGE))?;
    let Some(input) = o.input.clone() else {
        // Object files only: link them.
        let output = o.output.clone().ok_or("-o is needed to name the program linked")?;
        let scratch = Scratch::new()?;
        return link(&o, &scratch, &[], &output);
    };
    let file = simc_syntax::SourceFile::read(&input).map_err(|e| format!("cannot read {}: {}", input.display(), e))?;
    let unit = simc_syntax::parse_unit(&file).map_err(|d| d.render(&file))?;
    let is_module = matches!(unit, simc_syntax::ast::Unit::Module(_));
    if o.shared && !is_module {
        return Err("-shared compiles a module".into());
    }
    if o.interface_only && !is_module {
        return Err(format!("{} is a program, which has no interface", input.display()));
    }
    let lib_file = simc_syntax::SourceFile::with_base("library.sim", LIBRARY.as_bytes().to_vec(), LIBRARY_BASE);
    let library = if !is_module && uses_library(&file.text) {
        Some(simc_syntax::parse(&lib_file).map_err(|d| d.render(&lib_file))?)
    } else {
        None
    };
    let module = module_name(&input);
    let mut loader = FileLoader::new(o.search.clone());
    let src = match &unit {
        simc_syntax::ast::Unit::Program(p) => simc_sema::Source::Program(p),
        simc_syntax::ast::Unit::Module(m) => simc_sema::Source::Module(m),
    };
    let checked = simc_sema::check(src, &module, library.as_ref(), &mut loader);
    let hir = checked.map_err(|d| {
        let mut files = vec![&file, &lib_file];
        files.extend(loader.files.iter());
        d.render_in(&files)
    })?;
    let sir = simc_sir::lower(&hir, &module, &file);
    if o.emit_sir {
        return write_out(o.output.as_deref(), &simc_sir::print::print(&sir));
    }
    let c = simc_backend_c::emit(&sir, &simc_backend_c::Options { line_directives: o.line_directives, register: o.register });
    if o.emit_c {
        return write_out(o.output.as_deref(), &c);
    }

    let compile_only = o.compile_only || is_module;
    let output = o.output.clone().unwrap_or_else(|| {
        let stem = PathBuf::from(input.file_name().unwrap_or_default());
        if o.shared {
            PathBuf::from(format!("lib{}.so", module))
        } else if compile_only {
            stem.with_extension("o")
        } else {
            stem.with_extension("")
        }
    });
    if is_module {
        let dir = match &o.interface_dir {
            Some(d) => d.clone(),
            None => output.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        let object = std::path::absolute(&output).ok();
        let imports = hir.modules[1..].iter().map(|m| (m.name.clone(), m.hash.clone())).collect();
        let iface = Interface { name: module.clone(), object, imports, source: file.text.clone() };
        iface.write(&dir.join(format!("{}.simi", module)))?;
        if (!sir.exports.is_empty() || !sir.describe.procs.is_empty() || !sir.describe.classes.is_empty()) && !o.interface_only {
            let h = output.with_file_name(format!("{}.h", module));
            let source = input.file_name().unwrap_or_default().to_string_lossy();
            std::fs::write(&h, simc_backend_c::header(&sir, &source)).map_err(|e| format!("{}: {}", h.display(), e))?;
        }
        if o.interface_only {
            return Ok(());
        }
    }

    let scratch = Scratch::new()?;
    if o.shared {
        return shared_object(&o, &scratch, &sir, &c, &module, &loader, &output);
    }
    if o.gccjit {
        if compile_only {
            return gccjit_object(&o, &sir, &output);
        }
        let obj = scratch.dir.join(format!("{}.o", module));
        gccjit_object(&o, &sir, &obj)?;
        let mut inputs = vec![obj];
        inputs.extend(loader.objects.iter().cloned());
        return link(&o, &scratch, &inputs, &output);
    }
    let c_path = scratch.dir.join(format!("{}.c", module));
    std::fs::write(&c_path, &c).map_err(|e| e.to_string())?;
    if o.keep_c {
        std::fs::write(output.with_extension("c"), &c).map_err(|e| e.to_string())?;
    }
    if compile_only {
        let mut cmd = cc_command(&o, &scratch);
        cmd.arg("-c").arg("-o").arg(&output).arg(&c_path);
        return run_cc(&o, cmd);
    }
    let mut inputs = vec![c_path];
    inputs.extend(loader.objects.iter().cloned());
    link(&o, &scratch, &inputs, &output)
}

/// Builds the module as a shared object, which the interface names as the
/// module's object.  The objects of the modules it imports are left to the
/// program that links it, as for any object; the shared objects among them
/// are linked in so that this one records them as needed.
fn shared_object(
    o: &Opts,
    scratch: &Scratch,
    sir: &simc_sir::Module,
    c: &str,
    module: &str,
    loader: &FileLoader,
    output: &Path,
) -> Result<(), String> {
    let obj = scratch.dir.join(format!("{}.o", module));
    if o.gccjit {
        gccjit_object(o, sir, &obj)?;
    } else {
        let c_path = scratch.dir.join(format!("{}.c", module));
        std::fs::write(&c_path, c).map_err(|e| e.to_string())?;
        if o.keep_c {
            std::fs::write(output.with_extension("c"), c).map_err(|e| e.to_string())?;
        }
        let mut cmd = cc_command(o, scratch);
        cmd.arg("-c").arg("-o").arg(&obj).arg(&c_path);
        run_cc(o, cmd)?;
    }
    let mut cmd = Command::new(&o.cc);
    cmd.arg("-shared").arg("-o").arg(output).arg(&obj);
    cmd.args(loader.objects.iter().filter(|p| p.extension().is_some_and(|e| e == "so")));
    // The name a program records, so that it need not be where it was built.
    cmd.arg(format!("-Wl,-soname,{}", output.file_name().unwrap_or_default().to_string_lossy()));
    cmd.args(&o.link);
    run_cc(o, cmd)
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
