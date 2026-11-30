//! Module interface files (`.simi`): what a program or module importing a
//! module needs to check against it and to call its compiled code.
//!
//! An interface is a short header of text lines, then `source` and the
//! module's source as it was compiled:
//!
//! ```text
//! simula interface 1
//! module geom
//! hash 9c1e2f04a7b3d651
//! object /work/geom.o
//! import utilities 0a43b7e5f9c21d88
//! source
//! class geom; ...
//! ```
//!
//! The hash identifies the module's contents: the format, its name, the
//! compiler's version, the modules it was compiled against with their
//! hashes, and its source; not where its object file is.  So an interface
//! file is rewritten only when the module changes, and a module compiled
//! against an older version of another is detected.

use simc_sema::{LoadedModule, Loader};
use simc_syntax::SourceFile;
use std::path::{Path, PathBuf};

const FORMAT: &str = "simula interface 1";

pub struct Interface {
    pub name: String,
    pub object: Option<PathBuf>,
    pub imports: Vec<(String, String)>,
    pub source: Vec<u8>,
}

impl Interface {
    pub fn hash(&self) -> String {
        // FNV-1a, 64 bits: enough to tell versions of a module apart.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(FORMAT.as_bytes());
        feed(self.name.as_bytes());
        feed(env!("CARGO_PKG_VERSION").as_bytes());
        for (n, hash) in &self.imports {
            feed(n.as_bytes());
            feed(hash.as_bytes());
        }
        feed(&self.source);
        format!("{:016x}", h)
    }

    pub fn render(&self) -> Vec<u8> {
        let mut out = format!("{}\nmodule {}\nhash {}\n", FORMAT, self.name, self.hash());
        if let Some(o) = &self.object {
            out.push_str(&format!("object {}\n", o.display()));
        }
        for (n, h) in &self.imports {
            out.push_str(&format!("import {} {}\n", n, h));
        }
        out.push_str("source\n");
        let mut bytes = out.into_bytes();
        bytes.extend_from_slice(&self.source);
        bytes
    }

    pub fn parse(bytes: &[u8], path: &Path) -> Result<(Interface, String), String> {
        let bad = || format!("{} is not a Simula interface file of this version", path.display());
        let mut rest = bytes;
        let mut line = || -> Option<String> {
            let end = rest.iter().position(|&b| b == b'\n')?;
            let l = String::from_utf8_lossy(&rest[..end]).into_owned();
            rest = &rest[end + 1..];
            Some(l)
        };
        if line().as_deref() != Some(FORMAT) {
            return Err(bad());
        }
        let mut name = None;
        let mut hash = None;
        let mut object = None;
        let mut imports = Vec::new();
        loop {
            let l = line().ok_or_else(bad)?;
            if l == "source" {
                break;
            }
            match l.split_once(' ') {
                Some(("module", n)) => name = Some(n.to_string()),
                Some(("hash", h)) => hash = Some(h.to_string()),
                Some(("object", o)) => object = Some(PathBuf::from(o)),
                Some(("import", i)) => {
                    let (n, h) = i.split_once(' ').ok_or_else(bad)?;
                    imports.push((n.to_string(), h.to_string()));
                }
                _ => return Err(bad()),
            }
        }
        let i = Interface { name: name.ok_or_else(bad)?, object, imports, source: rest.to_vec() };
        Ok((i, hash.ok_or_else(bad)?))
    }

    /// Writes the interface to `path` unless the file there already holds
    /// it, so that what depends on it is not rebuilt for nothing.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let bytes = self.render();
        if std::fs::read(path).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        std::fs::write(path, bytes).map_err(|e| format!("cannot write {}: {}", path.display(), e))
    }
}

/// Where the spans of the first loaded module start; each gets a range of
/// its own, after the system classes' at 2^31.
const FIRST_BASE: u32 = (1 << 31) + (1 << 26);

/// The environment: the module of the file classes and system files, which
/// every program and module imports, built into simc.
pub const ENVIRONMENT: &str = "simenv";
pub const ENVIRONMENT_SOURCE: &str = include_str!("../../../runtime/environment.sim");

/// Finds interfaces in the directories of `-I` options, and the
/// environment in simc itself.
pub struct FileLoader {
    pub search: Vec<PathBuf>,
    /// The modules' sources, for rendering diagnostics.
    pub files: Vec<SourceFile>,
    /// The modules' object files, to link a program with.
    pub objects: Vec<PathBuf>,
}

impl FileLoader {
    pub fn new(search: Vec<PathBuf>) -> FileLoader {
        FileLoader { search, files: Vec::new(), objects: Vec::new() }
    }

    fn find(&self, name: &str) -> Option<PathBuf> {
        self.search.iter().map(|d| d.join(format!("{}.simi", name))).find(|p| p.is_file())
    }
}

impl Loader for FileLoader {
    fn load(&mut self, name: &str) -> Result<LoadedModule, String> {
        if name == ENVIRONMENT {
            let source = ENVIRONMENT_SOURCE.as_bytes().to_vec();
            let iface = Interface { name: name.to_string(), object: None, imports: Vec::new(), source: source.clone() };
            let base = FIRST_BASE + (self.files.len() as u32) * (1 << 26);
            let file = SourceFile::with_base("environment.sim", source, base);
            let unit = simc_syntax::parse_unit(&file).map_err(|d| d.render(&file))?;
            let simc_syntax::ast::Unit::Module(decls) = unit else { unreachable!("the environment is a module") };
            self.files.push(file);
            return Ok(LoadedModule { name: name.to_string(), hash: iface.hash(), imports: Vec::new(), decls });
        }
        let path = self.find(name).ok_or_else(|| {
            let dirs: Vec<String> = self.search.iter().map(|d| d.display().to_string()).collect();
            format!("no interface {}.simi in {}; compile the module with -c, or give its directory with -I", name, dirs.join(", "))
        })?;
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        let (iface, hash) = Interface::parse(&bytes, &path)?;
        if iface.hash() != hash {
            return Err(format!("{} was written by another version of simc; compile {} again", path.display(), iface.name));
        }
        let object = iface.object.clone().filter(|o| o.is_file()).unwrap_or_else(|| path.with_extension("o"));
        let base = FIRST_BASE + (self.files.len() as u32) * (1 << 26);
        let file = SourceFile::with_base(path.display().to_string(), iface.source.clone(), base);
        let unit = simc_syntax::parse_unit(&file).map_err(|d| d.render(&file))?;
        let decls = match unit {
            simc_syntax::ast::Unit::Module(m) => m,
            simc_syntax::ast::Unit::Program(_) => return Err(format!("{} holds a program, not a module", path.display())),
        };
        self.files.push(file);
        self.objects.push(object);
        Ok(LoadedModule { name: iface.name, hash, imports: iface.imports, decls })
    }
}
