//! Name resolution and type checking, from the AST to the HIR.
//!
//! Each block is handled in three passes so that names may be used before
//! their declaration within the block: declare every name (recursing into
//! class bodies, whose attributes are visible from outside), resolve the
//! types and prefixes, then check procedure and class bodies.

use crate::builtins::{Builtin, P};
use crate::hir::*;
use simc_syntax::ast::{self, AssignOp, BinOp, Mode, ParamSpec, TypeSpec, UnOp};
use simc_syntax::{Diagnostic, Diagnostics, Span};
use std::collections::{HashMap, HashSet};

/// The module of the file classes and system files, which every program
/// and module imports.  Built-in modules have capitalised names, which no
/// module compiled from a file has, so their symbols are their own.
pub const ENVIRONMENT: &str = "Simenv";

/// The procedure of SIMULATION that activation statements call.
const ACTIVATE: &str = "simulation__activate";

/// What is compiled: a program, or a module.
pub enum Source<'a> {
    Program(&'a ast::Program),
    Module(&'a ast::Module),
}

/// A module an external declaration names, as its interface gives it.
pub struct LoadedModule {
    pub name: String,
    pub hash: String,
    /// The modules it was compiled against, with their hashes then.
    pub imports: Vec<(String, String)>,
    pub decls: ast::Module,
}

/// Finds the interfaces of the modules external declarations name, by the
/// external identification where one is given.
pub trait Loader {
    fn load(&mut self, name: &str, identification: Option<&str>) -> Result<LoadedModule, String>;
}

/// Checks a program or module named `name`.  The declarations of `library`,
/// the system classes, enclose a program when given.
pub fn check(src: Source, name: &str, library: Option<&ast::Program>, loader: &mut dyn Loader) -> Result<Hir, Diagnostics> {
    let mut c = Checker {
        hir: Hir {
            scopes: Vec::new(),
            vars: Vec::new(),
            procs: Vec::new(),
            classes: Vec::new(),
            virtuals: Vec::new(),
            labels: Vec::new(),
            switches: Vec::new(),
            sigs: Vec::new(),
            modules: Vec::new(),
            is_module: matches!(src, Source::Module(_)),
            sys_start: None,
            sys_stop: None,
            exports: Vec::new(),
            export_methods: Vec::new(),
            protected: HashMap::new(),
            hidden: HashMap::new(),
            main: 0,
            main_body: Vec::new(),
            program: 0,
            arrays: Vec::new(),
        },
        diags: Diagnostics::default(),
        unit_names: HashMap::new(),
        global_names: HashMap::new(),
        cur_module: 0,
        loader,
        loaded: HashMap::new(),
        reached: HashMap::new(),
        expected: HashMap::new(),
        top: 0,
        sys_classes: None,
        virtual_sig_known: HashSet::new(),
        library: library.is_some(),
        protected: HashMap::new(),
        hidden: HashMap::new(),
        const_values: HashMap::new(),
        const_inits: HashMap::new(),
    };
    c.new_scope(ScopeKind::System, None, false);
    // Module 0 is the one compiled; its scope follows.
    c.hir.modules.push(ModuleInfo { name: name.to_string(), hash: String::new(), scope: 0 });
    let is_env = matches!(src, Source::Module(_)) && name == ENVIRONMENT;
    if !is_env {
        c.environment();
    }
    let top = c.top;
    let prog = match src {
        Source::Program(p) => p,
        Source::Module(m) => {
            let scope = c.new_scope(ScopeKind::Module(0), Some(top), false);
            c.hir.modules[0].scope = scope;
            c.hir.main = scope;
            let mut work = Work::default();
            c.declare(scope, &m.decls, &mut work);
            c.resolve(work.var_types.as_slice(), &work);
            if is_env {
                c.system_files(scope);
            }
            c.exports(scope, m);
            c.check_bodies(&work);
            c.record_protection();
            return if c.diags.is_empty() { Ok(c.hir) } else { Err(c.diags) };
        }
    };
    let main = c.new_scope(ScopeKind::Main, Some(top), false);
    c.hir.main = main;
    c.hir.program = main;
    c.hir.modules[0].scope = main;
    let body = if let Some(lib) = library {
        // The system classes are declared in the outermost block, the
        // program a block inside it.
        let mut work = Work::default();
        c.declare(main, &lib.block.decls, &mut work);
        c.resolve(work.var_types.as_slice(), &work);
        c.check_bodies(&work);
        let stmt = ast::Stmt { kind: ast::StmtKind::Block(prog.block.clone()), span: prog.block.span };
        let mut out = Vec::new();
        let first = c.hir.scopes.len();
        c.stmt(main, &stmt, &mut out);
        let program = (first..c.hir.scopes.len())
            .find(|&s| c.hir.scopes[s].parent == Some(main) && c.hir.scopes[s].kind == ScopeKind::Block);
        if let Some(s) = program {
            c.hir.program = s;
        }
        out
    } else if prog.block.prefix.is_some() {
        let mut out = Vec::new();
        if let Err(d) = c.prefixed_block(main, &prog.block, &mut out) {
            c.diags.push(d);
        }
        out
    } else {
        c.check_block_contents(main, &prog.block)
    };
    c.hir.main_body = body;
    if c.diags.is_empty() {
        Ok(c.hir)
    } else {
        Err(c.diags)
    }
}

struct Checker<'l> {
    hir: Hir,
    diags: Diagnostics,
    /// Generated-code names already used in each function.
    unit_names: HashMap<ScopeId, HashSet<String>>,
    /// Generated-code names of procedures and classes, which are global
    /// within the module whose symbols they are.
    global_names: HashMap<ModuleId, HashSet<String>>,
    /// The module whose declarations are being checked.
    cur_module: ModuleId,
    loader: &'l mut dyn Loader,
    loaded: HashMap<String, ModuleId>,
    /// The module each external item, a name and identification, reached.
    reached: HashMap<(String, Option<String>), ModuleId>,
    /// The hash each module not yet loaded must have, and the module
    /// compiled against it.
    expected: HashMap<String, (String, String)>,
    /// The scope enclosing programs and modules: inside the implicit
    /// inspection of sysin and sysout, once the environment is imported.
    top: ScopeId,
    /// The environment's infile and printfile, the classes of sysin and
    /// sysout.
    sys_classes: Option<(ClassId, ClassId)>,
    /// Virtuals whose parameters are settled, by an `is` clause or by the
    /// first matching declaration.
    virtual_sig_known: HashSet<VirtId>,
    /// Whether the system classes are declared, in the main scope.
    library: bool,
    /// The attributes each class's heading specifies as protected, and
    /// those it hides, with the class declaring each.
    protected: HashMap<ClassId, HashSet<String>>,
    hidden: HashMap<ClassId, HashMap<String, ClassId>>,
    /// The value of each constant, and the assignments storing the
    /// constants of each scope, made on entry.
    const_values: HashMap<VarId, Expr>,
    const_inits: HashMap<ScopeId, Vec<Stmt>>,
}

/// What pass 1 created and passes 2 and 3 must finish.
#[derive(Default)]
struct Work<'a> {
    var_types: Vec<(VarId, &'a TypeSpec)>,
    arrays: Vec<(VarId, Option<&'a TypeSpec>, &'a [Bounds])>,
    params: Vec<(VarId, &'a ast::Param)>,
    procs: Vec<(ProcId, &'a ast::ProcDecl)>,
    classes: Vec<(ClassId, &'a ast::ClassDecl, Vec<&'a ast::Stmt>)>,
    virtuals: Vec<(VirtId, &'a ast::VirtualSpec)>,
    switches: Vec<(SwitchId, &'a [ast::Expr])>,
    consts: Vec<(VarId, &'a ast::Expr)>,
}

type CResult<T> = Result<T, Diagnostic>;
type Bounds = (ast::Expr, ast::Expr);

fn err<T>(span: Span, msg: impl Into<String>) -> CResult<T> {
    Err(Diagnostic::error(span, msg))
}

impl Checker<'_> {
    fn error(&mut self, span: Span, msg: impl Into<String>) {
        self.diags.error(span, msg);
    }

    /// Creates a scope; a block is its own unit only if `own_unit`.
    fn new_scope(&mut self, kind: ScopeKind, parent: Option<ScopeId>, own_unit: bool) -> ScopeId {
        let id = self.hir.scopes.len();
        let (unit, func) = match kind {
            ScopeKind::Block | ScopeKind::Connect { .. } | ScopeKind::SysFile { .. } => {
                let p = &self.hir.scopes[parent.unwrap()];
                (if own_unit { id } else { p.unit }, p.func)
            }
            _ => (id, id),
        };
        let module = match kind {
            ScopeKind::Module(m) => m,
            _ => self.cur_module,
        };
        self.hir.scopes.push(Scope { kind, parent, unit, func, module, names: HashMap::new() });
        id
    }

    fn bind(&mut self, scope: ScopeId, id: &ast::Ident, b: Binding) {
        if self.hir.scopes[scope].names.insert(id.name.clone(), b).is_some() {
            self.error(id.span, format!("'{}' is declared twice in this block", id.name));
        }
    }

    fn unit_name(&mut self, func: ScopeId, name: &str) -> String {
        let used = self.unit_names.entry(func).or_default();
        let mut n = name.to_string();
        let mut k = 2;
        while !used.insert(n.clone()) {
            n = format!("{}_{}", name, k);
            k += 1;
        }
        n
    }

    /// A global name for a procedure or class: the names of the enclosing
    /// classes and procedures joined by `__`.
    fn global_name(&mut self, scope: ScopeId, name: &str) -> String {
        let mut parts = vec![name.to_string()];
        let mut s = Some(self.hir.scopes[scope].unit);
        while let Some(u) = s {
            match self.hir.scopes[u].kind {
                ScopeKind::Proc(p) => parts.push(self.hir.procs[p].name.clone()),
                ScopeKind::Class(c) => parts.push(self.hir.classes[c].name.clone()),
                _ => {}
            }
            s = self.hir.parent_unit(u);
        }
        parts.reverse();
        let base = parts.join("__");
        let mut n = base.clone();
        let mut k = 2;
        let used = self.global_names.entry(self.cur_module).or_default();
        while !used.insert(n.clone()) {
            n = format!("{}_{}", base, k);
            k += 1;
        }
        n
    }

    fn new_var(&mut self, scope: ScopeId, id: &ast::Ident, kind: VarKind, bind: bool) -> VarId {
        let unit = self.hir.scopes[scope].unit;
        let func = self.hir.scopes[scope].func;
        let c_name = if kind == VarKind::Result { "_result".to_string() } else { self.unit_name(func, &id.name) };
        let v = self.hir.vars.len();
        self.hir.vars.push(Var { name: id.name.clone(), c_name, ty: Ty::Void, kind, scope, unit, span: id.span });
        if bind {
            self.bind(scope, id, Binding::Var(v));
        }
        v
    }

    // ---- Blocks ------------------------------------------------------

    /// Declares, resolves and checks the declarations of a block, then
    /// checks its statements.
    fn check_block_contents(&mut self, scope: ScopeId, block: &ast::Block) -> Vec<Stmt> {
        let mut work = Work::default();
        self.declare_labels(scope, block.stmts.iter());
        self.declare(scope, &block.decls, &mut work);
        self.resolve(work.var_types.as_slice(), &work);
        self.check_bodies(&work);
        let mut out = self.take_const_inits(scope);
        for s in &block.stmts {
            self.stmt(scope, s, &mut out);
        }
        out
    }

    fn declare<'a>(&mut self, scope: ScopeId, decls: &'a [ast::Decl], work: &mut Work<'a>) {
        for d in decls {
            match &d.kind {
                ast::DeclKind::Var { ty, names } => {
                    for (id, value) in names {
                        let kind = if value.is_some() { VarKind::Const } else { VarKind::Local };
                        let v = self.new_var(scope, id, kind, true);
                        work.var_types.push((v, ty));
                        if let Some(value) = value {
                            work.consts.push((v, value));
                        }
                    }
                }
                ast::DeclKind::Array { ty, segments } => {
                    for seg in segments {
                        for id in &seg.names {
                            let v = self.new_var(scope, id, VarKind::Local, true);
                            work.arrays.push((v, ty.as_ref(), &seg.bounds));
                        }
                    }
                }
                ast::DeclKind::External { items, ty, .. } => {
                    for item in items {
                        let id = &item.name;
                        match self.import(id, item.identification.as_ref().map(|(t, _)| t.as_str())) {
                            Ok(m) => {
                                for (n, b) in self.module_names(m) {
                                    // Imported both directly and through
                                    // another module: the same declaration.
                                    if self.hir.scopes[scope].names.get(&n) == Some(&b) {
                                        continue;
                                    }
                                    self.bind(scope, &ast::Ident { name: n, span: id.span }, b);
                                }
                                if let Some(ts) = ty {
                                    self.check_external_type(scope, m, id, ts);
                                }
                            }
                            Err(d) => self.diags.push(d),
                        }
                    }
                }
                ast::DeclKind::Switch { name, targets } => {
                    let id = self.hir.switches.len();
                    let c_name = self.global_name(scope, &name.name);
                    self.hir.switches.push(Switch { name: name.name.clone(), c_name, scope, virt: None, elems: Vec::new(), span: d.span });
                    self.bind(scope, name, Binding::Switch(id));
                    work.switches.push((id, targets));
                }
                ast::DeclKind::Proc(_) | ast::DeclKind::ExternalC { .. } => {
                    let (p, external) = match &d.kind {
                        ast::DeclKind::Proc(p) => (p, None),
                        ast::DeclKind::ExternalC { name, decl } => (decl, Some(name.clone())),
                        _ => unreachable!(),
                    };
                    let id = self.hir.procs.len();
                    let c_name = self.global_name(scope, &p.name.name);
                    let pscope = self.new_scope(ScopeKind::Proc(id), Some(scope), false);
                    self.hir.procs.push(Proc {
                        name: p.name.name.clone(),
                        c_name,
                        result: Ty::Void,
                        params: Vec::new(),
                        result_var: None,
                        scope: pscope,
                        parent: scope,
                        body: Vec::new(),
                        body_scope: None,
                        virt: None,
                        external,
                        span: p.span,
                    });
                    self.bind(scope, &p.name, Binding::Proc(id));
                    let mut params = Vec::new();
                    for prm in &p.params {
                        let v = self.new_var(pscope, &prm.name, VarKind::Param(ParamMode::Value), true);
                        params.push(v);
                        work.params.push((v, prm));
                    }
                    self.hir.procs[id].params = params;
                    if p.result.is_some() {
                        let rv = self.new_var(pscope, &p.name, VarKind::Result, false);
                        self.hir.procs[id].result_var = Some(rv);
                    }
                    work.procs.push((id, p));
                }
                ast::DeclKind::Class(cd) => {
                    let id = self.hir.classes.len();
                    let c_name = self.global_name(scope, &cd.name.name);
                    let cscope = self.new_scope(ScopeKind::Class(id), Some(scope), false);
                    self.hir.classes.push(Class {
                        name: cd.name.name.clone(),
                        c_name,
                        prefix: None,
                        depth: 1,
                        params: Vec::new(),
                        attrs: Vec::new(),
                        scope: cscope,
                        parent: scope,
                        body: Vec::new(),
                        has_inner: false,
                        virtuals: Vec::new(),
                        n_slots: 0,
                        block: false,
                        span: cd.span,
                    });
                    self.bind(scope, &cd.name, Binding::Class(id));
                    for vs in &cd.virtuals {
                        let kind = match vs.spec {
                            ParamSpec::Proc(..) => VirtKind::Proc,
                            ParamSpec::Label => VirtKind::Label,
                            ParamSpec::Switch => VirtKind::Switch,
                            _ => {
                                self.error(vs.name.span, "only procedures, labels and switches can be virtual");
                                continue;
                            }
                        };
                        if self.hir.classes[id].virtuals.iter().any(|&v| self.hir.virtuals[v].name == vs.name.name) {
                            self.error(vs.name.span, format!("'{}' is specified virtual twice", vs.name.name));
                            continue;
                        }
                        let v = self.hir.virtuals.len();
                        let (params, result) = match kind {
                            VirtKind::Proc => (Vec::new(), Ty::Void),
                            VirtKind::Label => (Vec::new(), Ty::Label),
                            VirtKind::Switch => {
                                // The subscript belongs to no unit's storage, as a specification's parameters.
                                let iv = self.new_var(0, &vs.name, VarKind::Param(ParamMode::Value), false);
                                self.hir.vars[iv].ty = Ty::Int;
                                (vec![iv], Ty::Label)
                            }
                        };
                        self.hir.virtuals.push(Virtual {
                            name: vs.name.name.clone(),
                            kind,
                            class: id,
                            slot: 0,
                            params,
                            result,
                            span: vs.name.span,
                        });
                        self.hir.classes[id].virtuals.push(v);
                        work.virtuals.push((v, vs));
                    }
                    let mut params = Vec::new();
                    for prm in &cd.params {
                        let v = self.new_var(cscope, &prm.name, VarKind::Param(ParamMode::Value), true);
                        params.push(v);
                        work.params.push((v, prm));
                    }
                    let n_attrs_before = self.hir.vars.len();
                    // The outermost block of a class body holds its attributes.
                    let stmts: Vec<&ast::Stmt> = match &cd.body.kind {
                        ast::StmtKind::Block(b) if b.prefix.is_none() => {
                            self.declare(cscope, &b.decls, work);
                            b.stmts.iter().collect()
                        }
                        _ => vec![&*cd.body],
                    };
                    self.declare_labels(cscope, stmts.iter().copied());
                    let attrs: Vec<VarId> = params
                        .iter()
                        .copied()
                        .chain((n_attrs_before..self.hir.vars.len()).filter(|&v| self.hir.vars[v].scope == cscope))
                        .collect();
                    self.hir.classes[id].params = params;
                    self.hir.classes[id].attrs = attrs;
                    work.classes.push((id, cd, stmts));
                }
            }
        }
    }

    /// Imports the environment: its file classes become visible everywhere,
    /// and programs and modules go inside `inspect sysin do inspect sysout
    /// do`.
    fn environment(&mut self) {
        let id = ast::Ident { name: ENVIRONMENT.to_ascii_lowercase(), span: Span::default() };
        let m = match self.import(&id, Some("<simenv>")) {
            Ok(m) => m,
            Err(d) => {
                self.diags.push(d);
                return;
            }
        };
        for (n, b) in self.module_names(m) {
            self.hir.scopes[0].names.insert(n, b);
        }
        let Some((infile, printfile)) = self.sys_classes else { return };
        let sysin = self.new_scope(ScopeKind::SysFile { class: infile, out: false }, Some(0), false);
        self.top = self.new_scope(ScopeKind::SysFile { class: printfile, out: true }, Some(sysin), false);
        let scope = self.hir.modules[m].scope;
        let proc_named = |c: &Self, n: &str| match c.hir.scopes[scope].names.get(n) {
            Some(Binding::Proc(p)) => Some(*p),
            _ => None,
        };
        self.hir.sys_start = proc_named(self, "simenv__start");
        self.hir.sys_stop = proc_named(self, "simenv__stop");
    }

    /// Records what a module exports, checking that C can pass what its
    /// procedures take and give.
    fn exports(&mut self, scope: ScopeId, m: &ast::Module) {
        for (d, &export) in m.decls.iter().zip(&m.exported) {
            if !export {
                continue;
            }
            let (id, e) = match &d.kind {
                ast::DeclKind::Proc(p) => match self.hir.scopes[scope].names.get(&p.name.name) {
                    Some(Binding::Proc(id)) => (&p.name, Export::Proc(*id)),
                    _ => continue,
                },
                ast::DeclKind::Class(c) => match self.hir.scopes[scope].names.get(&c.name.name) {
                    Some(Binding::Class(id)) => (&c.name, Export::Class(*id)),
                    _ => continue,
                },
                _ => continue,
            };
            let problem = match e {
                Export::Proc(p) => self.unexportable(&self.hir.procs[p].params, self.hir.procs[p].result),
                Export::Class(c) => {
                    let params: Vec<VarId> = self.hir.chain(c).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
                    self.unexportable(&params, Ty::Void)
                }
            };
            match problem {
                Some(why) => self.error(id.span, format!("'{}' cannot be exported: {}", id.name, why)),
                None => {
                    self.hir.exports.push(e);
                    if let Export::Class(c) = e {
                        self.export_methods(c);
                    }
                }
            }
        }
    }

    /// The procedure attributes of class `c` C can call, exported with it:
    /// those declared at its level, and its virtual procedures, which are
    /// called through the object's class.
    fn export_methods(&mut self, c: ClassId) {
        let cscope = self.hir.classes[c].scope;
        for &v in &self.hir.classes[c].virtuals.clone() {
            let virt = &self.hir.virtuals[v];
            if self.unexportable(&virt.params.clone(), virt.result).is_none() {
                self.hir.export_methods.push((c, Method::Virtual(v)));
            }
        }
        for p in 0..self.hir.procs.len() {
            let pr = &self.hir.procs[p];
            if pr.parent != cscope || pr.external.is_some() {
                continue;
            }
            // A match of a virtual of this class is exported as the virtual.
            if pr.virt.is_some_and(|v| self.hir.virtuals[v].class == c) {
                continue;
            }
            if self.unexportable(&pr.params.clone(), pr.result).is_none() {
                let m = match pr.virt {
                    Some(v) => Method::Virtual(v),
                    None => Method::Proc(p),
                };
                self.hir.export_methods.push((c, m));
            }
        }
    }

    /// Why C cannot call something with these parameters and type, if it
    /// cannot: it can pass integers, reals, booleans, characters, texts and
    /// references, by value or by reference.
    fn unexportable(&self, params: &[VarId], result: Ty) -> Option<String> {
        let ok = |t: Ty| matches!(t, Ty::Int | Ty::Real | Ty::Bool | Ty::Char | Ty::Text | Ty::Ref(Some(_)));
        if result != Ty::Void && !ok(result) {
            return Some(format!("C cannot take a result of type {}", self.ty_name(result)));
        }
        for &p in params {
            let v = &self.hir.vars[p];
            if !ok(v.ty) {
                return Some(format!("C cannot pass '{}', of type {}", v.name, self.ty_name(v.ty)));
            }
            if v.kind == VarKind::Param(ParamMode::Name) {
                return Some(format!("C cannot pass '{}' by name", v.name));
            }
        }
        None
    }

    /// Notes the environment's infile and printfile, declared in `scope`,
    /// as the classes of sysin and sysout.
    fn system_files(&mut self, scope: ScopeId) {
        let class_named = |c: &Self, n: &str| match c.hir.scopes[scope].names.get(n) {
            Some(Binding::Class(k)) => Some(*k),
            _ => None,
        };
        if let (Some(i), Some(o)) = (class_named(self, "infile"), class_named(self, "printfile")) {
            self.sys_classes = Some((i, o));
        }
    }

    /// The module an external declaration names, loaded and checked the
    /// first time it is named.
    fn import(&mut self, id: &ast::Ident, identification: Option<&str>) -> CResult<ModuleId> {
        let key = (id.name.clone(), identification.map(str::to_string));
        if let Some(&m) = self.reached.get(&key) {
            return Ok(m);
        }
        let lm = self.loader.load(&id.name, identification).map_err(|e| Diagnostic::error(id.span, e))?;
        // The identifier of an external item is the module's own, or that of
        // a class or procedure it declares (Standard 6.5).
        let declares = lm.decls.decls.iter().any(|d| match &d.kind {
            ast::DeclKind::Class(c) => c.name.name == id.name,
            ast::DeclKind::Proc(p) => p.name.name == id.name,
            _ => false,
        });
        if !lm.name.eq_ignore_ascii_case(&id.name) && !declares {
            return err(id.span, format!("{} identifies module {}, which declares no {}", identification.unwrap_or(&id.name), lm.name.to_ascii_lowercase(), id.name));
        }
        if let Some(&m) = self.loaded.get(&lm.name) {
            self.reached.insert(key, m);
            return Ok(m);
        }
        if let Some((hash, by)) = self.expected.get(&lm.name) {
            if *hash != lm.hash {
                return err(id.span, format!("module {} has changed since {} was compiled; compile {} again", lm.name, by, by));
            }
        }
        for (dep, hash) in &lm.imports {
            match self.loaded.get(dep) {
                Some(&dm) if self.hir.modules[dm].hash != *hash => {
                    return err(id.span, format!("module {} has changed since {} was compiled; compile {} again", dep, lm.name, lm.name));
                }
                Some(_) => {}
                None => {
                    self.expected.entry(dep.clone()).or_insert((hash.clone(), lm.name.clone()));
                }
            }
        }
        let m = self.hir.modules.len();
        let scope = self.new_scope(ScopeKind::Module(m), Some(self.top), false);
        self.hir.modules.push(ModuleInfo { name: lm.name.clone(), hash: lm.hash.clone(), scope });
        self.loaded.insert(lm.name.clone(), m);
        self.reached.insert(key, m);
        let saved = std::mem::replace(&mut self.cur_module, m);
        let mut work = Work::default();
        self.declare(scope, &lm.decls.decls, &mut work);
        self.resolve(work.var_types.as_slice(), &work);
        if lm.name == ENVIRONMENT {
            self.system_files(scope);
        }
        self.check_bodies(&work);
        self.cur_module = saved;
        Ok(m)
    }

    /// Checks that the procedure `id` names in module `m` has the type an
    /// external declaration gives it.
    fn check_external_type(&mut self, scope: ScopeId, m: ModuleId, id: &ast::Ident, ts: &TypeSpec) {
        let mscope = self.hir.modules[m].scope;
        let Some(Binding::Proc(p)) = self.hir.scopes[mscope].names.get(&id.name).copied() else {
            self.error(id.span, format!("'{}' is not a procedure of the module", id.name));
            return;
        };
        match self.type_spec(scope, ts) {
            Ok(ty) if ty == self.hir.procs[p].result => {}
            Ok(_) => self.error(id.span, format!("'{}' does not have the type its external declaration gives it", id.name)),
            Err(d) => self.diags.push(d),
        }
    }

    /// The classes and procedures an external declaration of a module makes
    /// visible: those it declares and, as in cim, those of the modules it
    /// imports.
    fn module_names(&self, m: ModuleId) -> Vec<(String, Binding)> {
        let scope = self.hir.modules[m].scope;
        let mut own: Vec<(String, Binding)> = self.hir.scopes[scope]
            .names
            .iter()
            .filter(|(_, b)| matches!(b, Binding::Proc(_) | Binding::Class(_)))
            .map(|(n, b)| (n.clone(), *b))
            .collect();
        own.sort_by(|a, b| a.0.cmp(&b.0));
        own
    }

    /// Declares the labels of statements belonging to `scope`: those not
    /// inside a nested block with declarations or the body of a `for`
    /// statement, which have labels of their own.
    fn declare_labels<'a>(&mut self, scope: ScopeId, stmts: impl Iterator<Item = &'a ast::Stmt>) {
        let mut labels = Vec::new();
        for st in stmts {
            collect_labels(st, &mut labels);
        }
        for id in labels {
            let l = self.hir.labels.len();
            self.hir.labels.push(Label { name: id.name.clone(), scope, virt: None, span: id.span });
            self.bind(scope, id, Binding::Label(l));
        }
    }

    fn resolve(&mut self, var_types: &[(VarId, &TypeSpec)], work: &Work) {
        // Prefixes first, since types may name attributes of prefixes; an
        // enclosing class before the classes in its body, which may take
        // their prefixes from its own prefix's attributes.
        let mut in_order: Vec<_> = work.classes.iter().collect();
        in_order.sort_by_key(|(id, _, _)| *id);
        for (id, cd, _) in in_order {
            if let Some(p) = &cd.prefix {
                let parent = self.hir.classes[*id].parent;
                match self.lookup(parent, &p.name) {
                    Some((Binding::Class(pc), found)) => {
                        if found != parent {
                            self.error(p.span, format!(
                                "'{}' is not declared in the same block as '{}', so it cannot be its prefix",
                                p.name, cd.name.name
                            ));
                        } else if self.hir.is_subclass(pc, *id) {
                            self.error(p.span, "circular prefix chain");
                        } else {
                            self.hir.classes[*id].prefix = Some(pc);
                        }
                    }
                    _ => self.error(p.span, format!("'{}' is not a class", p.name)),
                }
            }
        }
        for (id, _, _) in &work.classes {
            self.hir.classes[*id].depth = self.hir.chain(*id).len() as u32;
        }
        self.protections(work);
        // Slots, prefixes first; a prefix is always declared in the same
        // block, so it is in this work list.
        let mut by_depth: Vec<ClassId> = work.classes.iter().map(|(id, _, _)| *id).collect();
        by_depth.sort_by_key(|&c| self.hir.classes[c].depth);
        for c in by_depth {
            let mut slot = self.hir.classes[c].prefix.map_or(0, |p| self.hir.classes[p].n_slots);
            for v in self.hir.classes[c].virtuals.clone() {
                self.hir.virtuals[v].slot = slot;
                slot += 1;
            }
            self.hir.classes[c].n_slots = slot;
        }
        for &(v, ts) in var_types {
            let scope = self.hir.vars[v].scope;
            match self.type_spec(scope, ts) {
                Ok(t) => self.hir.vars[v].ty = t,
                Err(d) => self.diags.push(d),
            }
        }
        for &(v, ts, _) in &work.arrays {
            let scope = self.hir.vars[v].scope;
            match self.array_type(scope, ts) {
                Ok(t) => self.hir.vars[v].ty = t,
                Err(d) => self.diags.push(d),
            }
        }
        for &(v, prm) in &work.params {
            let scope = self.hir.vars[v].scope;
            match self.param(scope, prm) {
                Ok((_, ParamMode::Name)) if matches!(self.hir.scopes[scope].kind, ScopeKind::Class(_)) => {
                    self.error(prm.name.span, "a class parameter cannot be called by name");
                }
                Ok((Ty::Proc(_), _)) if matches!(self.hir.scopes[scope].kind, ScopeKind::Class(_)) => {
                    self.error(prm.name.span, "a class parameter cannot be a procedure");
                }
                Ok((ty, mode)) => {
                    self.hir.vars[v].ty = ty;
                    self.hir.vars[v].kind = VarKind::Param(mode);
                }
                Err(d) => self.diags.push(d),
            }
        }
        for &(id, p) in &work.procs {
            if let Some(ts) = &p.result {
                let parent = self.hir.procs[id].parent;
                match self.type_spec(parent, ts) {
                    Ok(t) => {
                        self.hir.procs[id].result = t;
                        let rv = self.hir.procs[id].result_var.unwrap();
                        self.hir.vars[rv].ty = t;
                    }
                    Err(d) => self.diags.push(d),
                }
            }
        }
        for &(v, vs) in &work.virtuals {
            if self.hir.virtuals[v].kind != VirtKind::Proc {
                continue;
            }
            if let Err(d) = self.virtual_spec(v, vs) {
                self.diags.push(d);
            }
        }
        for (id, _, _) in &work.classes {
            self.match_virtual_attrs(*id);
        }
        for &(id, p) in &work.procs {
            let r = if self.hir.procs[id].external.is_some() { self.external_c(id, p) } else { self.match_virtual(id, p) };
            if let Err(d) = r {
                self.diags.push(d);
            }
        }
    }

    /// Checks what an external C procedure may take and give, following
    /// cim: no references, labels, switches or procedures; arrays of
    /// simple types only.  A simple parameter by name or by reference is
    /// passed as a pointer to the variable.
    fn external_c(&mut self, id: ProcId, p: &ast::ProcDecl) -> CResult<()> {
        let result = self.hir.procs[id].result;
        if matches!(result, Ty::Ref(_)) {
            return err(p.name.span, "an external C procedure cannot give a reference");
        }
        for &v in &self.hir.procs[id].params.clone() {
            let var = &self.hir.vars[v];
            let ok = match var.ty {
                Ty::Int | Ty::Real | Ty::Bool | Ty::Char | Ty::Text => true,
                Ty::Array(e) => matches!(e, Elem::Int | Elem::Real | Elem::Bool | Elem::Char),
                Ty::Proc(sig) => self.callable_from_c(sig),
                _ => false,
            };
            if !ok {
                let what = if matches!(var.ty, Ty::Proc(_)) {
                    "a procedure whose parameters and type are not integer, real, boolean, character or text, by value or reference".to_string()
                } else {
                    format!("a parameter of type {}", self.ty_name(var.ty))
                };
                return err(var.span, format!("an external C procedure cannot take {}", what));
            }
            if var.kind == VarKind::Param(ParamMode::Name) {
                self.hir.vars[v].kind = VarKind::Param(ParamMode::Ref);
            }
        }
        Ok(())
    }

    /// Records the protection parts.  `protected` and `hidden` name
    /// attributes of the class itself; `hidden` may also name a protected
    /// attribute of a prefix, which subclasses then no longer see.  A
    /// procedure matching a prefix's virtual is that prefix's attribute.
    fn protections(&mut self, work: &Work) {
        let own = |c: &Self, k: ClassId, n: &str| {
            c.hir.scopes[c.hir.classes[k].scope].names.contains_key(n)
                || c.hir.classes[k].virtuals.iter().any(|&v| c.hir.virtuals[v].name == n)
        };
        let matches_virtual = |c: &Self, k: ClassId, n: &str| {
            matches!(
                c.hir.scopes[c.hir.classes[k].scope].names.get(n),
                Some(Binding::Proc(_) | Binding::Label(_) | Binding::Switch(_))
            )
                && c.hir.chain(k).iter().any(|&p| c.hir.classes[p].virtuals.iter().any(|&v| c.hir.virtuals[v].name == n))
        };
        // Own attributes first, so that hiding a prefix's finds them.
        let mut of_prefix = Vec::new();
        for (id, cd, _) in &work.classes {
            let mut seen = HashSet::new();
            for p in &cd.protections {
                for n in &p.names {
                    if !seen.insert(n.name.clone()) {
                        self.error(n.span, format!("'{}' is specified twice as hidden or protected", n.name));
                        continue;
                    }
                    let hides_only = p.hidden && !p.protected;
                    if own(self, *id, &n.name) && !(hides_only && matches_virtual(self, *id, &n.name)) {
                        self.protected.entry(*id).or_default().insert(n.name.clone());
                        if p.hidden && p.protected {
                            self.hidden.entry(*id).or_default().insert(n.name.clone(), *id);
                        }
                    } else if hides_only {
                        of_prefix.push((*id, n));
                    } else {
                        self.error(n.span, format!("'{}' is not an attribute of class {}", n.name, cd.name.name));
                    }
                }
            }
        }
        // Prefixes first, so that a level a prefix hides is passed over.
        of_prefix.sort_by_key(|(id, _)| self.hir.classes[*id].depth);
        for (id, n) in of_prefix {
            let level = self
                .hir
                .chain(id)
                .into_iter()
                .rev()
                .skip(1)
                .find(|&k| own(self, k, &n.name) && self.hider(&n.name, k, id).is_none());
            match level {
                Some(k) if self.protected.get(&k).is_some_and(|s| s.contains(&n.name)) => {
                    self.hidden.entry(id).or_default().insert(n.name.clone(), k);
                }
                Some(_) => self.error(n.span, format!("'{}' is not protected in a prefix, so it cannot be hidden", n.name)),
                None => {
                    let name = &self.hir.classes[id].name;
                    self.error(n.span, format!("'{}' is not an attribute of class {}", n.name, name))
                }
            }
        }
    }

    /// Keeps, in the result, which attributes each class protects and which
    /// it hides from its subclasses, for what describes them at run time.
    fn record_protection(&mut self) {
        self.hir.protected = self.protected.clone();
        for (&c, names) in &self.hidden {
            let own: HashSet<String> = names.iter().filter(|&(_, &k)| k == c).map(|(n, _)| n.clone()).collect();
            if !own.is_empty() {
                self.hir.hidden.insert(c, own);
            }
        }
    }

    /// The class hiding attribute `name` of class `level` from the body of
    /// class `k`: a prefix of `k`, not `k` itself.
    fn hider(&self, name: &str, level: ClassId, k: ClassId) -> Option<ClassId> {
        self.hidden
            .iter()
            .find(|&(&h, names)| names.get(name) == Some(&level) && h != k && self.hir.is_subclass(k, h))
            .map(|(&h, _)| h)
    }

    /// The class whose protection part governs attribute `b` declared in
    /// class `k`: a match of a virtual is protected as the virtual is.
    fn protection_level(&self, k: ClassId, b: Binding) -> ClassId {
        match b {
            Binding::Proc(p) => self.hir.procs[p].virt.map_or(k, |v| self.hir.virtuals[v].class),
            Binding::Label(l) => self.hir.labels[l].virt.map_or(k, |v| self.hir.virtuals[v].class),
            Binding::Switch(s) => self.hir.switches[s].virt.map_or(k, |v| self.hir.virtuals[v].class),
            _ => k,
        }
    }

    /// Whether attribute `name` of class `level` may be used at `from`.
    /// A protected attribute may be used only inside the body of the class
    /// or of a subclass, and not inside the body of a subclass below a
    /// class that hides it.
    fn accessible(&self, name: &str, level: ClassId, from: ScopeId) -> bool {
        if !self.protected.get(&level).is_some_and(|s| s.contains(name)) {
            return true;
        }
        let mut s = Some(from);
        while let Some(id) = s {
            if let ScopeKind::Class(k) = self.hir.scopes[id].kind {
                if self.hir.is_subclass(k, level) && self.hider(name, level, k).is_none() {
                    return true;
                }
            }
            s = self.hir.scopes[id].parent;
        }
        false
    }

    /// Why a name not found at `scope` is not visible there, if it is an
    /// attribute that protection keeps out of reach.
    fn protection_note(&self, scope: ScopeId, name: &str) -> Option<String> {
        let mut s = Some(scope);
        while let Some(id) = s {
            let class = match self.hir.scopes[id].kind {
                ScopeKind::Class(k) | ScopeKind::Connect { class: k, .. } => Some(k),
                _ => None,
            };
            if let Some(k) = class {
                if self.lookup_attr(k, name, None).is_some() {
                    return Some(self.protection_message(k, name, scope));
                }
            }
            s = self.hir.scopes[id].parent;
        }
        None
    }

    /// Why attribute `name`, found through class `class`, cannot be used at
    /// `from`: the class hiding it there, or else the class protecting it.
    fn protection_message(&self, class: ClassId, name: &str, from: ScopeId) -> String {
        let level = self
            .hir
            .chain(class)
            .into_iter()
            .rev()
            .find_map(|k| match self.hir.scopes[self.hir.classes[k].scope].names.get(name) {
                Some(&b) => Some(self.protection_level(k, b)),
                None => self.hir.classes[k].virtuals.iter().any(|&v| self.hir.virtuals[v].name == name).then_some(k),
            })
            .unwrap_or(class);
        let enclosing: Vec<ClassId> = std::iter::successors(Some(from), |&s| self.hir.scopes[s].parent)
            .filter_map(|s| match self.hir.scopes[s].kind {
                ScopeKind::Class(k) => Some(k),
                _ => None,
            })
            .collect();
        let hider = enclosing.iter().find_map(|&k| self.hider(name, level, k));
        match hider {
            Some(h) => format!("'{}' is hidden by class {} and cannot be used here", name, self.hir.classes[h].name),
            None => format!("'{}' is protected in class {} and cannot be used here", name, self.hir.classes[level].name),
        }
    }

    /// Whether C can call a procedure of the signature through
    /// cim-callback.h: simple values and texts, not by name.
    fn callable_from_c(&self, sig: SigId) -> bool {
        let simple = |t: Ty| matches!(t, Ty::Int | Ty::Real | Ty::Bool | Ty::Char | Ty::Text);
        let s = &self.hir.sigs[sig];
        !s.switch
            && !s.open
            && (s.result == Ty::Void || simple(s.result))
            && s.params.iter().all(|&p| {
                let v = &self.hir.vars[p];
                simple(v.ty) && v.kind != VarKind::Param(ParamMode::Name)
            })
    }

    /// The result type and, with an `is` clause, the parameters of a
    /// virtual procedure.
    fn virtual_spec(&mut self, v: VirtId, vs: &ast::VirtualSpec) -> CResult<()> {
        let ParamSpec::Proc(result, decl) = &vs.spec else { unreachable!() };
        let scope = self.hir.classes[self.hir.virtuals[v].class].scope;
        if let Some(ts) = result {
            self.hir.virtuals[v].result = self.type_spec(scope, ts)?;
        }
        if let Some(decl) = decl {
            let mut params = Vec::new();
            for prm in &decl.params {
                let (ty, mode) = self.param(scope, prm)?;
                // Formal parameters of a specification belong to no unit's
                // storage; the system scope keeps them out of every frame.
                let pv = self.new_var(0, &prm.name, VarKind::Param(mode), false);
                self.hir.vars[pv].ty = ty;
                params.push(pv);
            }
            self.hir.virtuals[v].params = params;
            self.virtual_sig_known.insert(v);
            let t = match &decl.result {
                Some(ts) => self.type_spec(scope, ts)?,
                None => Ty::Void,
            };
            if result.is_some() && t != self.hir.virtuals[v].result {
                return err(vs.name.span, "the 'is' clause gives a different type");
            }
            self.hir.virtuals[v].result = t;
        }
        Ok(())
    }

    /// Finds the virtual a class attribute procedure matches, and checks
    /// that its parameters and type agree with it.  A virtual hidden by a
    /// prefix is matched no more.
    fn match_virtual(&mut self, id: ProcId, p: &ast::ProcDecl) -> CResult<()> {
        let ScopeKind::Class(c) = self.hir.scopes[self.hir.procs[id].parent].kind else {
            return Ok(());
        };
        let name = &self.hir.procs[id].name;
        let Some(v) = self.hir.chain(c).iter().rev().find_map(|&k| {
            let v = self.hir.classes[k].virtuals.iter().copied().find(|&v| &self.hir.virtuals[v].name == name)?;
            self.hider(name, k, c).is_none().then_some(v)
        }) else {
            return Ok(());
        };
        if self.hir.virtuals[v].kind != VirtKind::Proc {
            return err(p.name.span, format!("'{}' is not of the kind of its virtual specification", p.name.name));
        }
        self.hir.procs[id].virt = Some(v);
        let (virt, proc_) = (&self.hir.virtuals[v], &self.hir.procs[id]);
        if proc_.result != virt.result {
            return err(p.name.span, format!("'{}' does not have the type of its virtual specification", proc_.name));
        }
        if self.virtual_sig_known.insert(v) {
            self.hir.virtuals[v].params = proc_.params.clone();
            return Ok(());
        }
        let ok = virt.params.len() == proc_.params.len()
            && self.same_params(&virt.params, &proc_.params);
        if !ok {
            return err(p.name.span, format!("the parameters of '{}' do not match its virtual specification", proc_.name));
        }
        Ok(())
    }

    /// The virtual of the prefix chain of `c` that attribute `name` of `c`
    /// matches: the outermost not hidden from `c`.
    fn matched_virtual(&self, c: ClassId, name: &str) -> Option<VirtId> {
        self.hir.chain(c).iter().rev().find_map(|&k| {
            let v = self.hir.classes[k].virtuals.iter().copied().find(|&v| self.hir.virtuals[v].name == name)?;
            self.hider(name, k, c).is_none().then_some(v)
        })
    }

    /// Binds the labels and switches declared in class `c` to the virtual
    /// labels and switches they match.
    fn match_virtual_attrs(&mut self, c: ClassId) {
        let scope = self.hir.classes[c].scope;
        let mut attrs: Vec<(String, Binding)> = self.hir.scopes[scope]
            .names
            .iter()
            .filter(|(_, b)| matches!(b, Binding::Label(_) | Binding::Switch(_)))
            .map(|(n, b)| (n.clone(), *b))
            .collect();
        attrs.sort_by_key(|(n, _)| n.clone());
        for (name, b) in attrs {
            let Some(v) = self.matched_virtual(c, &name) else {
                continue;
            };
            let want = if matches!(b, Binding::Label(_)) { VirtKind::Label } else { VirtKind::Switch };
            let span = match b {
                Binding::Label(l) => self.hir.labels[l].span,
                Binding::Switch(s) => self.hir.switches[s].span,
                _ => unreachable!(),
            };
            if self.hir.virtuals[v].kind != want {
                self.error(span, format!("'{}' is not of the kind of its virtual specification", name));
                continue;
            }
            match b {
                Binding::Label(l) => self.hir.labels[l].virt = Some(v),
                Binding::Switch(s) => self.hir.switches[s].virt = Some(v),
                _ => unreachable!(),
            }
        }
    }

    fn type_spec(&self, scope: ScopeId, ts: &TypeSpec) -> CResult<Ty> {
        Ok(match ts {
            TypeSpec::Integer | TypeSpec::ShortInteger => Ty::Int,
            TypeSpec::Real | TypeSpec::LongReal => Ty::Real,
            TypeSpec::Boolean => Ty::Bool,
            TypeSpec::Character => Ty::Char,
            TypeSpec::Text => Ty::Text,
            TypeSpec::Ref(id) => match self.lookup(scope, &id.name) {
                Some((Binding::Class(c), _)) => Ty::Ref(Some(c)),
                _ => return err(id.span, format!("'{}' is not a class", id.name)),
            },
        })
    }

    /// `[type] array`; the type defaults to real.
    fn array_type(&self, scope: ScopeId, ts: Option<&TypeSpec>) -> CResult<Ty> {
        let elem = match ts {
            Some(ts) => self.type_spec(scope, ts)?,
            None => Ty::Real,
        };
        Ok(Ty::Array(Elem::of(elem).unwrap()))
    }

    fn param(&mut self, scope: ScopeId, p: &ast::Param) -> CResult<(Ty, ParamMode)> {
        let ty = match &p.spec {
            ParamSpec::Simple(ts) => self.type_spec(scope, ts)?,
            ParamSpec::Array(ts) => self.array_type(scope, ts.as_ref())?,
            ParamSpec::Proc(result, decl) => {
                if p.mode == Mode::Value {
                    return err(p.name.span, "a procedure parameter cannot be called by value");
                }
                let sig = match decl {
                    Some(decl) => self.signature(scope, result.as_ref(), decl, p.name.span)?,
                    None => {
                        let result = match result {
                            Some(ts) => self.type_spec(scope, ts)?,
                            None => Ty::Void,
                        };
                        self.open_sig(result)
                    }
                };
                // By name and by reference are the same for a procedure.
                return Ok((Ty::Proc(sig), ParamMode::Ref));
            }
            ParamSpec::Label => Ty::Label,
            ParamSpec::Switch => {
                if p.mode == Mode::Value {
                    return err(p.name.span, "a switch parameter cannot be called by value");
                }
                let index = ast::Ident { name: "index".into(), span: p.name.span };
                let iv = self.new_var(0, &index, VarKind::Param(ParamMode::Value), false);
                self.hir.vars[iv].ty = Ty::Int;
                self.hir.sigs.push(Sig { result: Ty::Label, params: vec![iv], switch: true, open: false });
                return Ok((Ty::Proc(self.hir.sigs.len() - 1), ParamMode::Ref));
            }
        };
        let mode = match p.mode {
            Mode::Name => ParamMode::Name,
            Mode::Value => {
                if ty.is_ref() {
                    return err(p.name.span, "a reference parameter cannot be called by value");
                }
                ParamMode::Value
            }
            Mode::Default => match ty {
                Ty::Text | Ty::Ref(_) | Ty::Array(_) => ParamMode::Ref,
                _ => ParamMode::Value,
            },
        };
        Ok((ty, mode))
    }

    /// The signature an `is` clause gives, checked against the type before
    /// `procedure` if any.
    fn signature(&mut self, scope: ScopeId, result: Option<&TypeSpec>, decl: &ast::ProcDecl, span: Span) -> CResult<SigId> {
        let mut params = Vec::new();
        for prm in &decl.params {
            let (ty, mode) = self.param(scope, prm)?;
            // Formal parameters of a specification belong to no unit's
            // storage; the system scope keeps them out of every frame.
            let pv = self.new_var(0, &prm.name, VarKind::Param(mode), false);
            self.hir.vars[pv].ty = ty;
            params.push(pv);
        }
        let ty = match &decl.result {
            Some(ts) => self.type_spec(scope, ts)?,
            None => Ty::Void,
        };
        if let Some(ts) = result {
            if self.type_spec(scope, ts)? != ty {
                return err(span, "the 'is' clause gives a different type");
            }
        }
        self.hir.sigs.push(Sig { result: ty, params, switch: false, open: false });
        Ok(self.hir.sigs.len() - 1)
    }

    /// The signature of a formal procedure specified by its type alone.
    fn open_sig(&mut self, result: Ty) -> SigId {
        self.hir.sigs.push(Sig { result, params: Vec::new(), switch: false, open: true });
        self.hir.sigs.len() - 1
    }

    /// Whether two types are the same, comparing procedure signatures by
    /// their parts.
    fn same_ty(&self, a: Ty, b: Ty) -> bool {
        match (a, b) {
            (Ty::Proc(x), Ty::Proc(y)) => {
                let (x, y) = (&self.hir.sigs[x], &self.hir.sigs[y]);
                x.switch == y.switch && x.open == y.open && self.same_ty(x.result, y.result) && self.same_params(&x.params, &y.params)
            }
            _ => a == b,
        }
    }

    fn same_params(&self, a: &[VarId], b: &[VarId]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(&a, &b)| {
                let (a, b) = (&self.hir.vars[a], &self.hir.vars[b]);
                a.kind == b.kind && self.same_ty(a.ty, b.ty)
            })
    }

    /// Checks a constant's value and records it, with the assignment that
    /// stores it on entry to its scope.
    fn constant(&mut self, v: VarId, value: &ast::Expr) -> CResult<()> {
        let (scope, ty, span) = (self.hir.vars[v].scope, self.hir.vars[v].ty, self.hir.vars[v].span);
        if !matches!(ty, Ty::Int | Ty::Real | Ty::Bool | Ty::Char | Ty::Text) {
            return err(span, format!("a constant cannot be of type {}", self.ty_name(ty)));
        }
        let x = self.expr(scope, value)?;
        let x = self.coerce(x, ty)?;
        if !is_constant(&x) {
            return err(value.span, "the value of a constant must be a constant expression");
        }
        let target = Self::mk(ExprKind::Var { var: v, via: self.hir.unit(scope) }, ty, span);
        let op = if ty == Ty::Text { AssignOp::Ref } else { AssignOp::Value };
        let init = Stmt { kind: StmtKind::Assign { targets: vec![target], op, value: x.clone() }, span };
        self.const_inits.entry(scope).or_default().push(init);
        self.const_values.insert(v, x);
        Ok(())
    }

    /// The assignments storing the constants of `scope`, for the start of
    /// its statements.
    fn take_const_inits(&mut self, scope: ScopeId) -> Vec<Stmt> {
        self.const_inits.remove(&scope).unwrap_or_default()
    }

    /// A procedure identifier as actual parameter for a formal procedure
    /// of signature `sig`: its parameters must be those specified, and its
    /// type too, except that any procedure may stand for an untyped one.
    /// Where either is specified by its type alone, the parameters are
    /// checked at run time.  Without `sig`, the actual parameter of a call
    /// through such a formal: a procedure of its own type.
    fn proc_actual(&mut self, scope: ScopeId, e: &ast::Expr, sig: Option<SigId>) -> CResult<Expr> {
        // The procedure, the unit it is found through, and for a procedure
        // attribute reached remotely or by inspect, the object.
        let (id, b, found, obj) = match &e.kind {
            ast::ExprKind::Name(id) => {
                let Some((b, found)) = self.lookup(scope, &id.name) else {
                    return err(id.span, format!("'{}' is not declared", id.name));
                };
                let obj = self.connected_object(found, e.span).map(|(o, _)| Box::new(o));
                (id, b, found, obj)
            }
            ast::ExprKind::Dot { obj, attr } => {
                let o = self.ref_expr(scope, obj)?;
                let Ty::Ref(Some(c)) = o.ty else {
                    return err(obj.span, "remote access through none");
                };
                let Some(b) = self.lookup_attr(c, &attr.name, Some(scope)) else {
                    return err(attr.span, format!("class {} has no attribute '{}'", self.hir.classes[c].name, attr.name));
                };
                (attr, b, scope, Some(Box::new(o)))
            }
            _ => return err(e.span, "expected a procedure identifier"),
        };
        if obj.is_some() && !matches!(b, Binding::Proc(_) | Binding::Virtual(_)) {
            return err(id.span, format!("'{}' is not a procedure attribute", id.name));
        }
        let via = self.hir.unit(found);
        let want_switch = sig.is_some_and(|s| self.hir.sigs[s].switch);
        let is_switch = match b {
            Binding::Switch(_) => true,
            Binding::Virtual(v) => self.hir.virtuals[v].kind == VirtKind::Switch,
            Binding::Var(var) => matches!(self.hir.vars[var].ty, Ty::Proc(s) if self.hir.sigs[s].switch),
            _ => false,
        };
        if is_switch != want_switch {
            let what = if want_switch { "switch" } else { "procedure" };
            return err(id.span, format!("'{}' is not a {}", id.name, what));
        }
        if let Binding::Virtual(virt) = b {
            if self.hir.virtuals[virt].kind == VirtKind::Switch {
                let actual = ProcActual::Virtual { virt, via };
                return Ok(Self::mk(ExprKind::ProcValue { actual, adapt: false, obj }, Ty::Proc(sig.unwrap()), e.span));
            }
        }
        if let Binding::Switch(switch) = b {
            if let Some(virt) = self.hir.switches[switch].virt {
                let actual = ProcActual::Virtual { virt, via };
                return Ok(Self::mk(ExprKind::ProcValue { actual, adapt: false, obj: None }, Ty::Proc(sig.unwrap()), e.span));
            }
        }
        if let Binding::Switch(switch) = b {
            if self.hir.switches[switch].scope != found {
                return err(id.span, "switches of a prefix are not supported yet");
            }
            let actual = ProcActual::Switch { switch, via };
            return Ok(Self::mk(ExprKind::ProcValue { actual, adapt: false, obj: None }, Ty::Proc(sig.unwrap()), e.span));
        }
        let (actual, params, result) = match b {
            Binding::Proc(p) if self.hir.procs[p].external.is_some() => {
                return err(id.span, "an external C procedure cannot be passed as a parameter")
            }
            Binding::Proc(p) => {
                let pr = &self.hir.procs[p];
                let actual = match pr.virt {
                    Some(virt) => ProcActual::Virtual { virt, via },
                    None => ProcActual::Decl { proc: p, via },
                };
                (actual, pr.params.clone(), pr.result)
            }
            Binding::Virtual(virt) => {
                let v = &self.hir.virtuals[virt];
                (ProcActual::Virtual { virt, via }, v.params.clone(), v.result)
            }
            Binding::Var(var) => match self.hir.vars[var].ty {
                Ty::Proc(s) => {
                    let s = &self.hir.sigs[s];
                    (ProcActual::Formal { var, via }, s.params.clone(), s.result)
                }
                _ => return err(id.span, format!("'{}' is not a procedure", id.name)),
            },
            Binding::Builtin(_) => {
                return err(id.span, "a standard procedure cannot be passed as a parameter")
            }
            _ => return err(id.span, format!("'{}' is not a procedure", id.name)),
        };
        let actual_open = matches!(b, Binding::Var(v) if matches!(self.hir.vars[v].ty, Ty::Proc(s) if self.hir.sigs[s].open));
        let sig = sig.unwrap_or_else(|| self.open_sig(result));
        let want = &self.hir.sigs[sig];
        if !want.open && !actual_open && !self.same_params(&params, &want.params.clone()) {
            return err(id.span, format!("the parameters of '{}' are not those specified", id.name));
        }
        let want_result = want.result;
        let widening = matches!((result, want_result), (Ty::Ref(Some(a)), Ty::Ref(Some(b))) if self.hir.is_subclass(a, b));
        let adapt = want_result == Ty::Void && result != Ty::Void;
        if !adapt && !widening && !self.same_ty(result, want_result) {
            return err(id.span, format!("'{}' does not have the type specified", id.name));
        }
        Ok(Self::mk(ExprKind::ProcValue { actual, adapt, obj }, Ty::Proc(sig), e.span))
    }

    fn check_bodies(&mut self, work: &Work) {
        for &(v, value) in &work.consts {
            if let Err(d) = self.constant(v, value) {
                self.diags.push(d);
            }
        }
        for &(v, _, bounds) in &work.arrays {
            let scope = self.hir.vars[v].scope;
            let mut bs = Vec::new();
            for (lo, hi) in bounds {
                let b = self.int_expr(scope, lo).and_then(|lo| Ok((lo, self.int_expr(scope, hi)?)));
                match b {
                    Ok(b) => bs.push(b),
                    Err(d) => self.diags.push(d),
                }
            }
            self.hir.arrays.push(ArrayDecl { var: v, bounds: bs });
        }
        for &(id, elems) in &work.switches {
            let scope = self.hir.switches[id].scope;
            let mut out = Vec::new();
            for e in elems {
                match self.label_expr(scope, e) {
                    Ok(x) => out.push(x),
                    Err(d) => self.diags.push(d),
                }
            }
            self.hir.switches[id].elems = out;
        }
        for &(id, p) in &work.procs {
            if self.hir.procs[id].external.is_some() {
                continue;
            }
            let pscope = self.hir.procs[id].scope;
            self.declare_labels(pscope, std::iter::once(&*p.body));
            let mut body = Vec::new();
            let first = self.hir.scopes.len();
            self.stmt(pscope, &p.body, &mut body);
            if let ast::StmtKind::Block(b) = &p.body.kind {
                if b.prefix.is_none() && !b.decls.is_empty() {
                    self.hir.procs[id].body_scope = Some(first);
                }
            }
            self.hir.procs[id].body = body;
        }
        for (id, _, stmts) in &work.classes {
            let cscope = self.hir.classes[*id].scope;
            let mut body = self.take_const_inits(cscope);
            for s in stmts {
                self.stmt(cscope, s, &mut body);
            }
            self.hir.classes[*id].body = body;
        }
    }

    // ---- Lookup ------------------------------------------------------

    /// Finds a name, searching outward and through the prefix chain of each
    /// enclosing class.  Returns the binding and the scope it was found in.
    fn lookup(&self, scope: ScopeId, name: &str) -> Option<(Binding, ScopeId)> {
        let mut s = Some(scope);
        while let Some(id) = s {
            let sc = &self.hir.scopes[id];
            if let Some(b) = sc.names.get(name) {
                return Some((*b, id));
            }
            match sc.kind {
                ScopeKind::Class(class) | ScopeKind::Connect { class, .. } | ScopeKind::SysFile { class, .. } => {
                    // Connection makes attributes visible but for labels and
                    // switches (4.8).
                    let connected = !matches!(sc.kind, ScopeKind::Class(_));
                    match self.lookup_attr(class, name, Some(scope)) {
                        Some(Binding::Label(_) | Binding::Switch(_)) if connected => {}
                        Some(b) => return Some((b, id)),
                        None => {}
                    }
                    // The one attribute of the fictitious prefix of every class (5.5.6).
                    if name == "detach" {
                        return Some((Binding::Builtin(Builtin::Detach), id));
                    }
                }
                ScopeKind::System => return Builtin::global(name).map(|b| (Binding::Builtin(b), id)),
                _ => {}
            }
            s = sc.parent;
        }
        None
    }

    /// Finds an attribute of a class or its prefixes, the innermost level
    /// first; at each level a declaration comes before a virtual
    /// specification.  With `from`, attributes protection keeps out of
    /// reach there are passed over.
    fn lookup_attr(&self, class: ClassId, name: &str, from: Option<ScopeId>) -> Option<Binding> {
        let mut c = Some(class);
        while let Some(k) = c {
            let cl = &self.hir.classes[k];
            let found = match self.hir.scopes[cl.scope].names.get(name) {
                Some(b) => Some(*b),
                None => cl.virtuals.iter().find(|&&v| self.hir.virtuals[v].name == name).map(|&v| Binding::Virtual(v)),
            };
            if let Some(b) = found {
                if from.is_none_or(|f| self.accessible(name, self.protection_level(k, b), f)) {
                    return Some(b);
                }
            }
            c = cl.prefix;
        }
        None
    }

    /// A call of a procedure attribute or virtual, lexical or through `obj`.
    fn call(&mut self, scope: ScopeId, b: Binding, obj: Option<Expr>, via: ScopeId, args: &[ast::Expr], span: Span) -> CResult<Expr> {
        let obj = obj.map(Box::new);
        let (kind, ty) = match b {
            Binding::Proc(p) => {
                let params = self.hir.procs[p].params.clone();
                let name = self.hir.procs[p].name.clone();
                let args = self.args(scope, &params, args, span, &name)?;
                let kind = match self.hir.procs[p].virt {
                    Some(virt) => ExprKind::VirtualCall { virt, obj, via, args },
                    None => ExprKind::Call { proc: p, obj, via, args },
                };
                (kind, self.hir.procs[p].result)
            }
            Binding::Virtual(virt) => {
                let params = self.hir.virtuals[virt].params.clone();
                let name = self.hir.virtuals[virt].name.clone();
                if obj.is_some() && self.hir.virtuals[virt].kind != VirtKind::Proc {
                    return err(span, format!("'{}' cannot be accessed remotely", name));
                }
                let args = self.args(scope, &params, args, span, &name)?;
                (ExprKind::VirtualCall { virt, obj, via, args }, self.hir.virtuals[virt].result)
            }
            _ => unreachable!(),
        };
        Ok(Self::mk(kind, ty, span))
    }

    fn lookup_class(&self, scope: ScopeId, id: &ast::Ident) -> CResult<(ClassId, ScopeId)> {
        match self.lookup(scope, &id.name) {
            Some((Binding::Class(c), s)) => Ok((c, s)),
            Some(_) => err(id.span, format!("'{}' is not a class", id.name)),
            None => err(id.span, format!("'{}' is not declared", id.name)),
        }
    }

    fn ty_name(&self, t: Ty) -> String {
        match t {
            Ty::Int => "integer".into(),
            Ty::Real => "real".into(),
            Ty::Bool => "boolean".into(),
            Ty::Char => "character".into(),
            Ty::Text => "text".into(),
            Ty::Ref(None) => "none".into(),
            Ty::Ref(Some(c)) => format!("ref({})", self.hir.classes[c].name),
            Ty::Array(e) => format!("{} array", self.ty_name(e.ty())),
            Ty::Label => "label".into(),
            Ty::Proc(_) => "procedure".into(),
            Ty::Void => "no value".into(),
        }
    }

    // ---- Statements --------------------------------------------------

    fn stmt(&mut self, scope: ScopeId, s: &ast::Stmt, out: &mut Vec<Stmt>) {
        if let Err(d) = self.stmt_inner(scope, s, out) {
            self.diags.push(d);
        }
    }

    fn stmts(&mut self, scope: ScopeId, s: &ast::Stmt) -> Vec<Stmt> {
        let mut out = Vec::new();
        self.stmt(scope, s, &mut out);
        out
    }

    fn stmt_inner(&mut self, scope: ScopeId, s: &ast::Stmt, out: &mut Vec<Stmt>) -> CResult<()> {
        let span = s.span;
        let kind = match &s.kind {
            ast::StmtKind::Empty => return Ok(()),
            ast::StmtKind::Block(b) => {
                if b.prefix.is_some() {
                    return self.prefixed_block(scope, b, out);
                }
                if b.decls.is_empty() {
                    for st in &b.stmts {
                        self.stmt(scope, st, out);
                    }
                } else {
                    let own_unit =
                        b.decls.iter().any(|d| matches!(d.kind, ast::DeclKind::Proc(_) | ast::DeclKind::Class(_)));
                    let bscope = self.new_scope(ScopeKind::Block, Some(scope), own_unit);
                    let body = self.check_block_contents(bscope, b);
                    out.push(Stmt { kind: StmtKind::Block { scope: bscope, body }, span });
                }
                return Ok(());
            }
            ast::StmtKind::Assign { targets, op, value } => self.assign(scope, targets, *op, value)?,
            ast::StmtKind::Expr(e) => {
                let e = self.expr_void(scope, e, true)?;
                match e.kind {
                    ExprKind::Call { .. }
                    | ExprKind::CallFormal { .. }
                    | ExprKind::VirtualCall { .. }
                    | ExprKind::Builtin { .. }
                    | ExprKind::New { .. } => {}
                    _ => return err(e.span, "this expression cannot be used as a statement"),
                }
                StmtKind::Expr(e)
            }
            ast::StmtKind::If { cond, then, els } => {
                let cond = self.bool_expr(scope, cond)?;
                let then = self.stmts(scope, then);
                let els = els.as_ref().map(|e| self.stmts(scope, e)).unwrap_or_default();
                StmtKind::If { cond, then, els }
            }
            ast::StmtKind::While { cond, body } => {
                let cond = self.bool_expr(scope, cond)?;
                let body = self.stmts(scope, body);
                StmtKind::While { cond, body }
            }
            ast::StmtKind::For { var, op, elems, body } => self.for_stmt(scope, var, *op, elems, body)?,
            ast::StmtKind::Inner => {
                let func = self.hir.scopes[scope].func;
                match self.hir.scopes[func].kind {
                    ScopeKind::Class(c) => {
                        if self.hir.classes[c].has_inner {
                            return err(span, "a class body may contain 'inner' only once");
                        }
                        self.hir.classes[c].has_inner = true;
                    }
                    _ => return err(span, "'inner' outside a class body"),
                }
                StmtKind::Inner
            }
            ast::StmtKind::Labeled { label, stmt } => {
                let Some((Binding::Label(l), _)) = self.lookup(scope, &label.name) else {
                    unreachable!("labels are declared before their block is checked")
                };
                out.push(Stmt { kind: StmtKind::Label(l), span: label.span });
                return self.stmt_inner(scope, stmt, out);
            }
            ast::StmtKind::Goto(target) => StmtKind::Goto(self.label_expr(scope, target)?),
            ast::StmtKind::Activate { reactivate, obj, how } => {
                // A call of SIMULATION's activation procedure: (reactivate,
                // process, code, time, other process, prior), the code being
                // 0 direct, 1 at, 2 delay, 3 before, 4 after.
                let lit = |kind| ast::Expr { kind, span };
                let none = lit(ast::ExprKind::None);
                let zero = lit(ast::ExprKind::Int(0));
                let (code, time, other, prior) = match how {
                    ast::Activation::Direct => (0, zero, none, false),
                    ast::Activation::At { time, prior } => (1, time.clone(), none, *prior),
                    ast::Activation::Delay { time, prior } => (2, time.clone(), none, *prior),
                    ast::Activation::Before(y) => (3, zero, y.clone(), false),
                    ast::Activation::After(y) => (4, zero, y.clone(), false),
                };
                let args = [
                    lit(ast::ExprKind::Bool(*reactivate)),
                    obj.clone(),
                    lit(ast::ExprKind::Int(code)),
                    time,
                    other,
                    lit(ast::ExprKind::Bool(prior)),
                ];
                let id = ast::Ident { name: ACTIVATE.into(), span };
                if self.lookup(scope, ACTIVATE).is_none() {
                    return err(span, "an activation statement must be inside a block prefixed by SIMULATION");
                }
                StmtKind::Expr(self.name(scope, &id, &args, span)?)
            }
            ast::StmtKind::Inspect { obj, do_, whens, otherwise } => {
                return self.inspect(scope, obj, do_.as_deref(), whens, otherwise.as_deref(), span, out)
            }
        };
        out.push(Stmt { kind, span });
        Ok(())
    }

    /// A prefixed block, as an anonymous subclass of its prefix whose body is
    /// the block, and the generation of an object of it.
    fn prefixed_block(&mut self, scope: ScopeId, b: &ast::Block, out: &mut Vec<Stmt>) -> CResult<()> {
        let (p, args) = b.prefix.as_ref().unwrap();
        let (pc, found) = self.lookup_class(scope, p)?;
        let system_class = self.library && found == self.hir.main;
        if self.hir.unit(found) != self.hir.unit(scope) && !system_class {
            return err(p.span, format!("'{}' is not declared in the same block, so it cannot prefix this block", p.name));
        }
        let id = self.hir.classes.len();
        let c_name = self.global_name(scope, "block");
        let cscope = self.new_scope(ScopeKind::Class(id), Some(scope), false);
        let prefix = &self.hir.classes[pc];
        let class = Class {
            name: prefix.name.clone(),
            c_name,
            prefix: Some(pc),
            depth: prefix.depth + 1,
            params: Vec::new(),
            attrs: Vec::new(),
            scope: cscope,
            parent: scope,
            body: Vec::new(),
            has_inner: false,
            virtuals: Vec::new(),
            n_slots: prefix.n_slots,
            block: true,
            span: b.span,
        };
        self.hir.classes.push(class);
        let n_before = self.hir.vars.len();
        let mut work = Work::default();
        self.declare_labels(cscope, b.stmts.iter());
        self.declare(cscope, &b.decls, &mut work);
        self.hir.classes[id].attrs = (n_before..self.hir.vars.len()).filter(|&v| self.hir.vars[v].scope == cscope).collect();
        self.resolve(work.var_types.as_slice(), &work);
        self.match_virtual_attrs(id);
        self.check_bodies(&work);
        let mut body = self.take_const_inits(cscope);
        for st in &b.stmts {
            self.stmt(cscope, st, &mut body);
        }
        self.hir.classes[id].body = body;
        let params: Vec<VarId> = self.hir.chain(pc).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
        let args = self.args(scope, &params, args, b.span, &p.name)?;
        let new = Self::mk(ExprKind::New { class: id, via: self.hir.unit(scope), args }, Ty::Ref(Some(id)), b.span);
        out.push(Stmt { kind: StmtKind::Expr(new), span: b.span });
        Ok(())
    }

    /// `inspect`, as an assignment of the object to a hidden variable and
    /// tests of it, each clause's statement in a connection scope.
    #[allow(clippy::too_many_arguments)]
    fn inspect(
        &mut self,
        scope: ScopeId,
        obj: &ast::Expr,
        do_: Option<&ast::Stmt>,
        whens: &[ast::WhenClause],
        otherwise: Option<&ast::Stmt>,
        span: Span,
        out: &mut Vec<Stmt>,
    ) -> CResult<()> {
        let o = self.ref_expr(scope, obj)?;
        let Ty::Ref(Some(stat)) = o.ty else {
            return err(o.span, "cannot inspect none");
        };
        let id = ast::Ident { name: "inspect".into(), span };
        let var = self.new_var(scope, &id, VarKind::Local, false);
        self.hir.vars[var].ty = o.ty;
        let via = self.hir.unit(scope);
        let var_e = Self::mk(ExprKind::Var { var, via }, o.ty, span);
        out.push(Stmt { kind: StmtKind::Assign { targets: vec![var_e.clone()], op: AssignOp::Ref, value: o }, span });

        let clause = |c: &mut Self, class: ClassId, body: &ast::Stmt| {
            let cs = c.new_scope(ScopeKind::Connect { class, var }, Some(scope), false);
            c.stmts(cs, body)
        };
        let mut els = match otherwise {
            Some(s) => self.stmts(scope, s),
            None => Vec::new(),
        };
        if let Some(d) = do_ {
            let then = clause(self, stat, d);
            let cond = Self::mk(
                ExprKind::Binary { op: BinOp::RefNe, lhs: Box::new(var_e), rhs: Box::new(Self::mk(ExprKind::None, Ty::Ref(None), span)) },
                Ty::Bool,
                span,
            );
            out.push(Stmt { kind: StmtKind::If { cond, then, els }, span });
            return Ok(());
        }
        // The clauses are tried in order, so build the chain from the end.
        let mut tests = Vec::new();
        for w in whens {
            let (c, _) = self.lookup_class(scope, &w.class)?;
            tests.push((c, clause(self, c, &w.body), w.class.span));
        }
        for (c, then, wspan) in tests.into_iter().rev() {
            let cond = Self::mk(ExprKind::In { obj: Box::new(var_e.clone()), class: c }, Ty::Bool, wspan);
            els = vec![Stmt { kind: StmtKind::If { cond, then, els }, span: wspan }];
        }
        out.extend(els);
        Ok(())
    }

    fn assign(&mut self, scope: ScopeId, targets: &[ast::Expr], op: AssignOp, value: &ast::Expr) -> CResult<StmtKind> {
        let targets: Vec<Expr> = targets.iter().map(|t| self.target(scope, t, op)).collect::<CResult<_>>()?;
        for t in &targets {
            match (op, t.ty) {
                (AssignOp::Value, Ty::Ref(_)) => return err(t.span, "use ':-' to assign references"),
                (AssignOp::Ref, ty) if !matches!(ty, Ty::Ref(_) | Ty::Text) => {
                    return err(t.span, format!("':-' cannot assign to a variable of type {}", self.ty_name(ty)))
                }
                _ => {}
            }
        }
        let value = self.expr(scope, value)?;
        let last = targets.last().unwrap().ty;
        let value = self.coerce(value, last)?;
        for w in targets.windows(2) {
            self.check_assignable(w[1].ty, w[0].ty, w[0].span)?;
        }
        Ok(StmtKind::Assign { targets, op, value })
    }

    fn check_assignable(&self, from: Ty, to: Ty, span: Span) -> CResult<()> {
        let ok = from == to
            || (from.is_arith() && to.is_arith())
            || matches!((from, to), (Ty::Ref(_), Ty::Ref(_)));
        if ok {
            Ok(())
        } else {
            err(span, format!("cannot assign {} to {}", self.ty_name(from), self.ty_name(to)))
        }
    }

    fn for_stmt(
        &mut self,
        scope: ScopeId,
        var: &ast::Ident,
        op: AssignOp,
        elems: &[ast::ForElem],
        body: &ast::Stmt,
    ) -> CResult<StmtKind> {
        let var_e = ast::Expr { kind: ast::ExprKind::Name(var.clone()), span: var.span };
        let v = self.lvalue(scope, &var_e)?;
        // An identifier, so a field is an attribute seen through connection.
        if !matches!(v.kind, ExprKind::Var { .. } | ExprKind::Field { .. }) {
            return err(var.span, "the controlled variable must be a simple variable");
        }
        let vt = v.ty;
        match (op, vt) {
            (AssignOp::Value, Ty::Ref(_)) => return err(var.span, "use ':-' for a reference controlled variable"),
            (AssignOp::Ref, t) if !matches!(t, Ty::Ref(_) | Ty::Text) => return err(var.span, "use ':=' here"),
            _ => {}
        }
        let mut out = Vec::new();
        for el in elems {
            out.push(match el {
                ast::ForElem::Expr(e) => {
                    let e = self.expr(scope, e)?;
                    ForElem::Expr(self.coerce(e, vt)?)
                }
                ast::ForElem::StepUntil { init, step, until } => {
                    if !vt.is_arith() {
                        return err(var.span, "step-until needs an arithmetic controlled variable");
                    }
                    let init = self.expr(scope, init)?;
                    let step = self.arith_expr(scope, step)?;
                    let until = self.arith_expr(scope, until)?;
                    ForElem::StepUntil { init: self.coerce(init, vt)?, step: self.coerce(step, vt)?, until: self.coerce(until, vt)? }
                }
                ast::ForElem::While { value, cond } => {
                    let value = self.expr(scope, value)?;
                    let cond = self.bool_expr(scope, cond)?;
                    ForElem::While { value: self.coerce(value, vt)?, cond }
                }
            });
        }
        let mut labels = Vec::new();
        collect_labels(body, &mut labels);
        let body = if labels.is_empty() {
            self.stmts(scope, body)
        } else {
            let bscope = self.new_scope(ScopeKind::Block, Some(scope), false);
            self.declare_labels(bscope, std::iter::once(body));
            let inner = self.stmts(bscope, body);
            vec![Stmt { kind: StmtKind::Block { scope: bscope, body: inner }, span: body.span }]
        };
        Ok(StmtKind::For { var: v, op, elems: out, body })
    }

    // ---- Expressions -------------------------------------------------

    fn expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        self.expr_void(scope, e, false)
    }

    fn bool_expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let x = self.expr(scope, e)?;
        if x.ty != Ty::Bool {
            return err(x.span, format!("expected a boolean expression, found {}", self.ty_name(x.ty)));
        }
        Ok(x)
    }

    fn arith_expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let x = self.expr(scope, e)?;
        if !x.ty.is_arith() {
            return err(x.span, format!("expected an arithmetic expression, found {}", self.ty_name(x.ty)));
        }
        Ok(x)
    }

    /// An arithmetic expression converted to integer, as for subscripts.
    fn int_expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let x = self.arith_expr(scope, e)?;
        self.coerce(x, Ty::Int)
    }

    /// A designational expression.
    fn label_expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let x = self.expr(scope, e)?;
        if x.ty != Ty::Label {
            return err(x.span, format!("expected a label, found {}", self.ty_name(x.ty)));
        }
        Ok(x)
    }

    fn ref_expr(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let x = self.expr(scope, e)?;
        if !x.ty.is_ref() {
            return err(x.span, format!("expected an object reference, found {}", self.ty_name(x.ty)));
        }
        Ok(x)
    }

    /// Checks something that can be assigned to.  The name of an enclosing
    /// typed procedure denotes its result variable here.
    fn lvalue(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        if let ast::ExprKind::Name(id) = &e.kind {
            if let Some((Binding::Proc(p), _)) = self.lookup(scope, &id.name) {
                let mut s = Some(scope);
                while let Some(k) = s {
                    if self.hir.scopes[k].kind == ScopeKind::Proc(p) {
                        return match self.hir.procs[p].result_var {
                            Some(rv) => Ok(Expr {
                                kind: ExprKind::Var { var: rv, via: k },
                                ty: self.hir.vars[rv].ty,
                                span: e.span,
                            }),
                            None => err(e.span, format!("'{}' has no value to assign", id.name)),
                        };
                    }
                    s = self.hir.scopes[k].parent;
                }
            }
        }
        if let ast::ExprKind::Name(id) = &e.kind {
            if let Some((Binding::Var(v), _)) = self.lookup(scope, &id.name) {
                if self.hir.vars[v].kind == VarKind::Const {
                    return err(e.span, format!("'{}' is a constant", id.name));
                }
            }
        }
        let x = self.expr(scope, e)?;
        match x.kind {
            _ if matches!(x.ty, Ty::Array(_)) => err(e.span, "an array cannot be assigned to"),
            _ if x.ty == Ty::Label => err(e.span, "a label cannot be assigned to"),
            _ if matches!(x.ty, Ty::Proc(_)) => err(e.span, "a procedure cannot be assigned to"),
            ExprKind::Var { .. } | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::NameParam { .. } => Ok(x),
            _ => err(e.span, "this cannot be assigned to"),
        }
    }

    /// The target of an assignment: something that can be assigned to, or
    /// for a text value assignment any text expression, whose characters
    /// get the value.
    fn target(&mut self, scope: ScopeId, e: &ast::Expr, op: AssignOp) -> CResult<Expr> {
        match self.lvalue(scope, e) {
            Err(d) if op == AssignOp::Value => match self.expr(scope, e) {
                Ok(x) if x.ty == Ty::Text => Ok(x),
                _ => Err(d),
            },
            r => r,
        }
    }

    fn mk(kind: ExprKind, ty: Ty, span: Span) -> Expr {
        Expr { kind, ty, span }
    }

    /// Converts `e` for assignment or transmission to a `to` location.
    fn coerce(&self, e: Expr, to: Ty) -> CResult<Expr> {
        let span = e.span;
        match (e.ty, to) {
            (a, b) if a == b => Ok(e),
            (Ty::Int, Ty::Real) | (Ty::Real, Ty::Int) => Ok(Self::mk(ExprKind::Convert(Box::new(e)), to, span)),
            (Ty::Ref(None), Ty::Ref(_)) => Ok(Expr { ty: to, ..e }),
            (Ty::Ref(Some(s)), Ty::Ref(Some(t))) => {
                if self.hir.is_subclass(s, t) {
                    Ok(e)
                } else if self.hir.is_subclass(t, s) {
                    Ok(Self::mk(ExprKind::Qua { obj: Box::new(e), class: t }, to, span))
                } else {
                    err(span, format!("{} is not compatible with {}", self.ty_name(e.ty), self.ty_name(to)))
                }
            }
            (from, _) => err(span, format!("expected {}, found {}", self.ty_name(to), self.ty_name(from))),
        }
    }

    fn expr_void(&mut self, scope: ScopeId, e: &ast::Expr, allow_void: bool) -> CResult<Expr> {
        let x = self.expr_inner(scope, e)?;
        if x.ty == Ty::Void && !allow_void {
            return err(e.span, "this procedure has no value");
        }
        Ok(x)
    }

    fn expr_inner(&mut self, scope: ScopeId, e: &ast::Expr) -> CResult<Expr> {
        let span = e.span;
        use ast::ExprKind as A;
        Ok(match &e.kind {
            A::Int(v) => Self::mk(ExprKind::Int(*v), Ty::Int, span),
            A::Real(v) => Self::mk(ExprKind::Real(*v), Ty::Real, span),
            A::Char(v) => Self::mk(ExprKind::Char(*v), Ty::Char, span),
            A::Text(v) => Self::mk(ExprKind::Text(v.clone()), Ty::Text, span),
            A::Bool(v) => Self::mk(ExprKind::Bool(*v), Ty::Bool, span),
            A::None => Self::mk(ExprKind::None, Ty::Ref(None), span),
            A::Notext => Self::mk(ExprKind::Notext, Ty::Text, span),
            A::Paren(inner) => {
                let x = self.expr(scope, inner)?;
                // A text variable in parentheses is a value: an anonymous
                // copy of the variable, so its pos is the copy's (3.7, 8.2).
                let var = matches!(x.kind, ExprKind::Var { .. } | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::NameParam { .. });
                if x.ty == Ty::Text && var {
                    Self::mk(ExprKind::Convert(Box::new(x)), Ty::Text, span)
                } else {
                    x
                }
            }
            A::Name(id) => self.name(scope, id, &[], span)?,
            A::Call { callee, args } => match &callee.kind {
                A::Name(id) => self.name(scope, id, args, span)?,
                A::Dot { obj, attr } => self.dot(scope, obj, attr, args, span)?,
                _ => return err(callee.span, "this cannot be called"),
            },
            A::Dot { obj, attr } => self.dot(scope, obj, attr, &[], span)?,
            A::Qua { obj, class } => {
                let o = self.ref_expr(scope, obj)?;
                if matches!(o.kind, ExprKind::None) {
                    return err(span, "'none' cannot be qualified");
                }
                let (c, _) = self.lookup_class(scope, class)?;
                if let Ty::Ref(Some(s)) = o.ty {
                    if !self.hir.is_subclass(s, c) && !self.hir.is_subclass(c, s) {
                        return err(span, format!("{} can never be qualified by {}", self.ty_name(o.ty), class.name));
                    }
                }
                Self::mk(ExprKind::Qua { obj: Box::new(o), class: c }, Ty::Ref(Some(c)), span)
            }
            A::This(id) => {
                // The innermost class body of C or a subclass, or connection
                // block qualified by one, gives the object (3.8).
                let (c, _) = self.lookup_class(scope, id)?;
                let mut s = Some(scope);
                loop {
                    let Some(u) = s else {
                        return err(span, format!("'this {}' outside the body of {} and of connection blocks for it", id.name, id.name));
                    };
                    match self.hir.scopes[u].kind {
                        ScopeKind::Class(k) if self.hir.is_subclass(k, c) => {
                            break Self::mk(ExprKind::This { class: c, via: u }, Ty::Ref(Some(c)), span);
                        }
                        ScopeKind::Connect { class: k, .. } | ScopeKind::SysFile { class: k, .. } if self.hir.is_subclass(k, c) => {
                            let (obj, _) = self.connected_object(u, span).unwrap();
                            break Self::mk(ExprKind::Qua { obj: Box::new(obj), class: c }, Ty::Ref(Some(c)), span);
                        }
                        _ => {}
                    }
                    s = self.hir.scopes[u].parent;
                }
            }
            A::New { class, args } => {
                let (c, found) = self.lookup_class(scope, class)?;
                let params: Vec<VarId> =
                    self.hir.chain(c).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
                let args = self.args(scope, &params, args, span, &class.name)?;
                Self::mk(ExprKind::New { class: c, via: self.hir.unit(found), args }, Ty::Ref(Some(c)), span)
            }
            A::Is { obj, class } | A::In { obj, class } => {
                let o = self.ref_expr(scope, obj)?;
                let (c, _) = self.lookup_class(scope, class)?;
                let obj = Box::new(o);
                let kind = if matches!(e.kind, A::Is { .. }) {
                    ExprKind::Is { obj, class: c }
                } else {
                    ExprKind::In { obj, class: c }
                };
                Self::mk(kind, Ty::Bool, span)
            }
            A::Unary { op, expr } => {
                let x = self.expr(scope, expr)?;
                match op {
                    UnOp::Not if x.ty == Ty::Bool => {}
                    UnOp::Neg | UnOp::Plus if x.ty.is_arith() => {}
                    _ => return err(span, format!("operator not applicable to {}", self.ty_name(x.ty))),
                }
                if *op == UnOp::Plus {
                    return Ok(x);
                }
                let ty = x.ty;
                Self::mk(ExprKind::Unary { op: *op, expr: Box::new(x) }, ty, span)
            }
            A::Binary { op, lhs, rhs } => {
                let l = self.expr(scope, lhs)?;
                let r = self.expr(scope, rhs)?;
                self.binary(*op, l, r, span)?
            }
            A::If { cond, then, els } => {
                let c = self.bool_expr(scope, cond)?;
                let t = self.expr(scope, then)?;
                let f = self.expr(scope, els)?;
                let ty = self.unify(t.ty, f.ty).ok_or_else(|| {
                    Diagnostic::error(
                        span,
                        format!("the branches have different types, {} and {}", self.ty_name(t.ty), self.ty_name(f.ty)),
                    )
                })?;
                let t = self.coerce(t, ty)?;
                let f = self.coerce(f, ty)?;
                Self::mk(ExprKind::Cond { cond: Box::new(c), then: Box::new(t), els: Box::new(f) }, ty, span)
            }
        })
    }

    /// The common type of two expressions, for conditional expressions.
    fn unify(&self, a: Ty, b: Ty) -> Option<Ty> {
        match (a, b) {
            _ if a == b => Some(a),
            (Ty::Int, Ty::Real) | (Ty::Real, Ty::Int) => Some(Ty::Real),
            (Ty::Ref(None), Ty::Ref(_)) => Some(b),
            (Ty::Ref(_), Ty::Ref(None)) => Some(a),
            // The innermost class including both (3.8).
            (Ty::Ref(Some(x)), Ty::Ref(Some(y))) => {
                self.hir.chain(x).into_iter().rev().find(|&k| self.hir.is_subclass(y, k)).map(|k| Ty::Ref(Some(k)))
            }
            _ => None,
        }
    }

    fn binary(&self, op: BinOp, l: Expr, r: Expr, span: Span) -> CResult<Expr> {
        let bad = || {
            err(span, format!("operator not applicable to {} and {}", self.ty_name(l.ty), self.ty_name(r.ty)))
        };
        let (lt, rt) = (l.ty, r.ty);
        let bin = |l: Expr, r: Expr, ty: Ty| Self::mk(ExprKind::Binary { op, lhs: Box::new(l), rhs: Box::new(r) }, ty, span);
        let arith_common = |l: Expr, r: Expr, real: bool| -> CResult<(Expr, Expr)> {
            let t = if real || lt == Ty::Real || rt == Ty::Real { Ty::Real } else { Ty::Int };
            Ok((self.coerce(l, t)?, self.coerce(r, t)?))
        };
        Ok(match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                if !lt.is_arith() || !rt.is_arith() {
                    return bad();
                }
                let (l, r) = arith_common(l, r, false)?;
                let ty = l.ty;
                bin(l, r, ty)
            }
            BinOp::Div => {
                if !lt.is_arith() || !rt.is_arith() {
                    return bad();
                }
                let (l, r) = arith_common(l, r, true)?;
                bin(l, r, Ty::Real)
            }
            BinOp::IntDiv => {
                if lt != Ty::Int || rt != Ty::Int {
                    return err(span, "'//' needs integer operands");
                }
                bin(l, r, Ty::Int)
            }
            BinOp::Pow => {
                if !lt.is_arith() || !rt.is_arith() {
                    return bad();
                }
                let ty = if lt == Ty::Int && rt == Ty::Int { Ty::Int } else { Ty::Real };
                let l = self.coerce(l, if ty == Ty::Int { Ty::Int } else { Ty::Real })?;
                bin(l, r, ty)
            }
            BinOp::Concat => {
                if lt != Ty::Text || rt != Ty::Text {
                    return bad();
                }
                bin(l, r, Ty::Text)
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if lt.is_arith() && rt.is_arith() {
                    let (l, r) = arith_common(l, r, false)?;
                    bin(l, r, Ty::Bool)
                } else if lt == rt
                    && (matches!(lt, Ty::Char | Ty::Text) || (lt == Ty::Bool && matches!(op, BinOp::Eq | BinOp::Ne)))
                {
                    bin(l, r, Ty::Bool)
                } else {
                    return bad();
                }
            }
            BinOp::RefEq | BinOp::RefNe => {
                if lt.is_ref() && rt.is_ref() {
                    if self.unify(lt, rt).is_none() {
                        return bad();
                    }
                    bin(l, r, Ty::Bool)
                } else if lt == Ty::Text && rt == Ty::Text {
                    bin(l, r, Ty::Bool)
                } else {
                    return bad();
                }
            }
            BinOp::And | BinOp::Or | BinOp::Imp | BinOp::Eqv | BinOp::AndThen | BinOp::OrElse => {
                if lt != Ty::Bool || rt != Ty::Bool {
                    return bad();
                }
                bin(l, r, Ty::Bool)
            }
        })
    }

    /// Checks actual parameters against formal parameter variables.
    fn args(&mut self, scope: ScopeId, params: &[VarId], args: &[ast::Expr], span: Span, what: &str) -> CResult<Vec<Expr>> {
        if params.len() != args.len() {
            return err(span, format!("'{}' takes {} parameter(s), {} given", what, params.len(), args.len()));
        }
        let mut out = Vec::new();
        for (&p, a) in params.iter().zip(args) {
            let (ty, kind) = (self.hir.vars[p].ty, self.hir.vars[p].kind);
            if let Ty::Proc(sig) = ty {
                out.push(self.proc_actual(scope, a, Some(sig))?);
                continue;
            }
            let x = self.expr(scope, a)?;
            if kind != VarKind::Param(ParamMode::Name) {
                out.push(self.coerce(x, ty)?);
                continue;
            }
            let assignable = matches!(
                x.kind,
                ExprKind::Var { .. } | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::NameParam { .. }
            ) && !matches!(x.ty, Ty::Array(_) | Ty::Label);
            let target = if assignable {
                self.check_assignable(ty, x.ty, x.span)?;
                Some(Box::new(x.clone()))
            } else {
                None
            };
            let span = x.span;
            let get = Box::new(self.coerce(x, ty)?);
            out.push(Self::mk(ExprKind::Thunk { get, target, via: self.hir.unit(scope) }, ty, span));
        }
        Ok(out)
    }

    /// The actual parameters of a call through a formal procedure specified
    /// by its type alone, which the procedure passed checks at run time:
    /// a procedure identifier as a procedure, an array as itself, anything
    /// else as a name parameter of its own type, which serves a formal
    /// parameter of any mode.
    fn open_args(&mut self, scope: ScopeId, args: &[ast::Expr]) -> CResult<Vec<Expr>> {
        let mut out = Vec::new();
        for a in args {
            if self.names_procedure(scope, a) {
                out.push(self.proc_actual(scope, a, None)?);
                continue;
            }
            let x = self.expr(scope, a)?;
            match x.ty {
                Ty::Array(_) => out.push(x),
                Ty::Void => return err(x.span, "a procedure without a type has no value"),
                Ty::Label | Ty::Proc(_) => {
                    return err(x.span, "a label or switch cannot be passed to a procedure specified without an 'is' clause")
                }
                ty => {
                    let assignable =
                        matches!(x.kind, ExprKind::Var { .. } | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::NameParam { .. });
                    let target = assignable.then(|| Box::new(x.clone()));
                    let span = x.span;
                    out.push(Self::mk(ExprKind::Thunk { get: Box::new(x), target, via: self.hir.unit(scope) }, ty, span));
                }
            }
        }
        Ok(out)
    }

    /// Whether an actual parameter is a procedure identifier, possibly
    /// remote, without parameters of its own.
    fn names_procedure(&mut self, scope: ScopeId, e: &ast::Expr) -> bool {
        let b = match &e.kind {
            ast::ExprKind::Name(id) => self.lookup(scope, &id.name).map(|(b, _)| b),
            ast::ExprKind::Dot { obj, attr } => match self.expr(scope, obj).map(|o| o.ty) {
                Ok(Ty::Ref(Some(c))) => self.lookup_attr(c, &attr.name, Some(scope)),
                _ => None,
            },
            _ => None,
        };
        match b {
            Some(Binding::Proc(p)) => self.hir.procs[p].external.is_none(),
            Some(Binding::Virtual(v)) => self.hir.virtuals[v].kind == VirtKind::Proc,
            Some(Binding::Var(v)) => matches!(self.hir.vars[v].ty, Ty::Proc(s) if !self.hir.sigs[s].switch),
            _ => false,
        }
    }

    /// A name, possibly with actual parameters.
    fn name(&mut self, scope: ScopeId, id: &ast::Ident, args: &[ast::Expr], span: Span) -> CResult<Expr> {
        let Some((b, found)) = self.lookup(scope, &id.name) else {
            let msg = self.protection_note(scope, &id.name).unwrap_or_else(|| format!("'{}' is not declared", id.name));
            return err(id.span, msg);
        };
        let via = self.hir.unit(found);
        if b == Binding::Builtin(Builtin::Detach) {
            let obj = match (self.connected_object(found, span), self.hir.scopes[found].kind) {
                (Some((obj, _)), _) => obj,
                (None, ScopeKind::Class(class)) => Self::mk(ExprKind::This { class, via }, Ty::Ref(Some(class)), span),
                _ => unreachable!(),
            };
            return self.detach(obj, args, span);
        }
        if let Some((obj, _)) = self.connected_object(found, span) {
            return self.connected(scope, b, obj, args, id, span);
        }
        match b {
            Binding::Var(v) if matches!(self.hir.vars[v].ty, Ty::Proc(_)) => {
                let Ty::Proc(sig) = self.hir.vars[v].ty else { unreachable!() };
                let args = if self.hir.sigs[sig].open {
                    self.open_args(scope, args)?
                } else {
                    let params = self.hir.sigs[sig].params.clone();
                    self.args(scope, &params, args, span, &id.name)?
                };
                Ok(Self::mk(ExprKind::CallFormal { var: v, via, args }, self.hir.sigs[sig].result, span))
            }
            Binding::Var(v) if self.const_values.contains_key(&v) && args.is_empty() => {
                Ok(Expr { span, ..self.const_values[&v].clone() })
            }
            Binding::Var(v) => {
                let kind = if self.hir.vars[v].kind == VarKind::Param(ParamMode::Name) {
                    ExprKind::NameParam { var: v, via }
                } else {
                    ExprKind::Var { var: v, via }
                };
                let x = Self::mk(kind, self.hir.vars[v].ty, span);
                self.subscripts(scope, x, args, &id.name)
            }
            Binding::Proc(_) | Binding::Virtual(_) => self.call(scope, b, None, via, args, span),
            Binding::Builtin(f) => self.builtin(scope, f, None, args, span, &id.name),
            Binding::Class(_) => err(id.span, format!("'{}' is a class; use 'new {}'", id.name, id.name)),
            Binding::Label(l) if self.hir.labels[l].virt.is_some() => {
                let virt = self.hir.labels[l].virt.unwrap();
                self.call(scope, Binding::Virtual(virt), None, via, args, span)
            }
            Binding::Switch(sw) if self.hir.switches[sw].virt.is_some() => {
                let virt = self.hir.switches[sw].virt.unwrap();
                self.call(scope, Binding::Virtual(virt), None, via, args, span)
            }
            Binding::Label(l) => {
                if self.hir.labels[l].scope != found {
                    return err(id.span, "labels of a prefix's body are not supported yet");
                }
                if !args.is_empty() {
                    return err(span, format!("'{}' is a label", id.name));
                }
                Ok(Self::mk(ExprKind::Label { label: l, via }, Ty::Label, span))
            }
            Binding::Switch(sw) => {
                if self.hir.switches[sw].scope != found {
                    return err(id.span, "switches of a prefix are not supported yet");
                }
                let [index] = args else {
                    return err(span, format!("the switch '{}' needs one subscript", id.name));
                };
                let index = Box::new(self.int_expr(scope, index)?);
                Ok(Self::mk(ExprKind::SwitchElem { switch: sw, via, index }, Ty::Label, span))
            }
        }
    }

    /// The object whose attributes a connection scope makes visible, as an
    /// expression qualified by the scope's class: the object inspected, or
    /// sysin or sysout.
    fn connected_object(&self, found: ScopeId, span: Span) -> Option<(Expr, ClassId)> {
        match self.hir.scopes[found].kind {
            ScopeKind::Connect { class, var } => {
                let vt = self.hir.vars[var].ty;
                let mut obj = Self::mk(ExprKind::Var { var, via: self.hir.unit(found) }, vt, span);
                if let Ty::Ref(Some(stat)) = vt {
                    if stat != class && !self.hir.is_subclass(stat, class) {
                        obj = Self::mk(ExprKind::Qua { obj: Box::new(obj), class }, Ty::Ref(Some(class)), span);
                    }
                }
                Some((obj, class))
            }
            ScopeKind::SysFile { class, out } => {
                let f = if out { Builtin::SysOut } else { Builtin::SysIn };
                Some((Self::mk(ExprKind::Builtin { f, args: Vec::new() }, Ty::Ref(Some(class)), span), class))
            }
            _ => None,
        }
    }

    /// An attribute of the object inspected in a connection scope.
    fn connected(&mut self, scope: ScopeId, b: Binding, obj: Expr, args: &[ast::Expr], id: &ast::Ident, span: Span) -> CResult<Expr> {
        match b {
            Binding::Var(v) => {
                let x = Self::mk(ExprKind::Field { obj: Box::new(obj), var: v }, self.hir.vars[v].ty, span);
                self.subscripts(scope, x, args, &id.name)
            }
            Binding::Proc(_) | Binding::Virtual(_) => {
                let via = self.hir.unit(scope);
                self.call(scope, b, Some(obj), via, args, span)
            }
            _ => err(id.span, format!("'{}' cannot be used through inspect", id.name)),
        }
    }

    /// A variable, or an element if it is an array with subscripts.
    fn subscripts(&mut self, scope: ScopeId, x: Expr, args: &[ast::Expr], name: &str) -> CResult<Expr> {
        if args.is_empty() {
            return Ok(x);
        }
        let Ty::Array(elem) = x.ty else {
            return err(x.span, format!("'{}' is neither a procedure nor an array", name));
        };
        let index = args.iter().map(|a| self.int_expr(scope, a)).collect::<CResult<_>>()?;
        let span = x.span;
        Ok(Self::mk(ExprKind::Index { array: Box::new(x), index }, elem.ty(), span))
    }

    /// `obj.attr`, possibly with actual parameters.
    fn dot(&mut self, scope: ScopeId, obj: &ast::Expr, attr: &ast::Ident, args: &[ast::Expr], span: Span) -> CResult<Expr> {
        let o = self.expr(scope, obj)?;
        match o.ty {
            Ty::Text => match Builtin::text_attr(&attr.name) {
                Some(f) => self.builtin(scope, f, Some(o), args, span, &attr.name),
                None => err(attr.span, format!("text has no attribute '{}'", attr.name)),
            },
            Ty::Ref(Some(c)) => match self.lookup_attr(c, &attr.name, Some(scope)) {
                Some(Binding::Var(v)) => {
                    let x = Self::mk(ExprKind::Field { obj: Box::new(o), var: v }, self.hir.vars[v].ty, span);
                    self.subscripts(scope, x, args, &attr.name)
                }
                Some(b @ (Binding::Proc(_) | Binding::Virtual(_))) => {
                    let via = self.hir.unit(scope);
                    self.call(scope, b, Some(o), via, args, span)
                }
                Some(_) => err(attr.span, format!("'{}' cannot be accessed remotely", attr.name)),
                None if attr.name == "detach" => self.detach(o, args, span),
                None if self.lookup_attr(c, &attr.name, None).is_some() => {
                    err(attr.span, self.protection_message(c, &attr.name, scope))
                }
                None => err(attr.span, format!("class {} has no attribute '{}'", self.hir.classes[c].name, attr.name)),
            },
            Ty::Ref(None) => err(obj.span, "remote access through none"),
            t => err(obj.span, format!("{} has no attributes", self.ty_name(t))),
        }
    }

    /// `obj.detach`.
    fn detach(&self, obj: Expr, args: &[ast::Expr], span: Span) -> CResult<Expr> {
        if !args.is_empty() {
            return err(span, "'detach' takes no parameters");
        }
        Ok(Self::mk(ExprKind::Builtin { f: Builtin::Detach, args: vec![obj] }, Ty::Void, span))
    }

    fn builtin(
        &mut self,
        scope: ScopeId,
        f: Builtin,
        text: Option<Expr>,
        args: &[ast::Expr],
        span: Span,
        name: &str,
    ) -> CResult<Expr> {
        let (params, result) = f.signature();
        if matches!(f, Builtin::SysIn | Builtin::SysOut) {
            if !args.is_empty() {
                return err(span, format!("'{}' takes no parameters", name));
            }
            let Some((i, o)) = self.sys_classes else {
                return err(span, format!("'{}' is not declared here", name));
            };
            let class = if f == Builtin::SysIn { i } else { o };
            return Ok(Self::mk(ExprKind::Builtin { f, args: Vec::new() }, Ty::Ref(Some(class)), span));
        }
        if params.len() != args.len() {
            return err(span, format!("'{}' takes {} parameter(s), {} given", name, params.len(), args.len()));
        }
        let mut xs: Vec<Expr> = args.iter().map(|a| self.expr(scope, a)).collect::<CResult<_>>()?;
        // Generic arithmetic procedures take the type of their arguments.
        let arith = if xs.iter().zip(params).any(|(x, p)| *p == P::Arith && x.ty == Ty::Real) { Ty::Real } else { Ty::Int };
        let mut out: Vec<Expr> = text.into_iter().collect();
        for (x, p) in xs.drain(..).zip(params) {
            let t = match p {
                P::T(t) => *t,
                P::Arith => {
                    if !x.ty.is_arith() {
                        return err(x.span, format!("expected an arithmetic value, found {}", self.ty_name(x.ty)));
                    }
                    arith
                }
                P::AnyArray => {
                    if !matches!(x.ty, Ty::Array(_)) {
                        return err(x.span, format!("expected an array, found {}", self.ty_name(x.ty)));
                    }
                    x.ty
                }
                P::AnyRef => {
                    if !x.ty.is_ref() {
                        return err(x.span, format!("expected an object reference, found {}", self.ty_name(x.ty)));
                    }
                    x.ty
                }
                P::RealArray => {
                    if x.ty != Ty::Array(Elem::Real) {
                        return err(x.span, format!("expected a real array, found {}", self.ty_name(x.ty)));
                    }
                    x.ty
                }
                P::Stream => {
                    // Not a name parameter (9.9): the drawing advances the variable itself.
                    let var = matches!(x.kind, ExprKind::Var { .. } | ExprKind::Field { .. } | ExprKind::Index { .. });
                    if x.ty != Ty::Int || !var {
                        return err(x.span, "the stream of a random drawing must be an integer variable");
                    }
                    x.ty
                }
            };
            out.push(self.coerce(x, t)?);
        }
        let ty = match result {
            P::T(t) => t,
            P::Arith => arith,
            P::AnyArray | P::AnyRef | P::RealArray | P::Stream => unreachable!(),
        };
        Ok(Self::mk(ExprKind::Builtin { f, args: out }, ty, span))
    }
}

/// The labels of a statement, outside nested blocks with declarations and
/// `for` bodies.
fn collect_labels<'a>(s: &'a ast::Stmt, out: &mut Vec<&'a ast::Ident>) {
    use ast::StmtKind as S;
    match &s.kind {
        S::Labeled { label, stmt } => {
            out.push(label);
            collect_labels(stmt, out);
        }
        S::Block(b) if b.decls.is_empty() && b.prefix.is_none() => b.stmts.iter().for_each(|st| collect_labels(st, out)),
        S::If { then, els, .. } => {
            collect_labels(then, out);
            if let Some(e) = els {
                collect_labels(e, out);
            }
        }
        S::While { body, .. } => collect_labels(body, out),
        S::Inspect { do_, whens, otherwise, .. } => {
            do_.iter().chain(otherwise).for_each(|st| collect_labels(st, out));
            whens.iter().for_each(|w| collect_labels(&w.body, out));
        }
        _ => {}
    }
}

/// Whether an expression is made of literals and operators only.
fn is_constant(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Real(_)
        | ExprKind::Bool(_)
        | ExprKind::Char(_)
        | ExprKind::Text(_)
        | ExprKind::Notext => true,
        ExprKind::Unary { expr, .. } | ExprKind::Convert(expr) => is_constant(expr),
        ExprKind::Binary { lhs, rhs, .. } => is_constant(lhs) && is_constant(rhs),
        ExprKind::Cond { cond, then, els } => is_constant(cond) && is_constant(then) && is_constant(els),
        _ => false,
    }
}
