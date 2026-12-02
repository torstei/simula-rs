//! Lowering from the checked HIR to SIR.
//!
//! Decisions made here, so that no backend has to:
//! - which units (main block, procedures, blocks declaring procedures or
//!   classes) need a frame struct, and whether it lives on the stack or the
//!   heap;
//! - which variables live in a frame (those used by nested procedures or
//!   classes) and which are plain C locals;
//! - how each non-local access walks the static links;
//! - evaluation order: operands are spilled to temporaries where a later
//!   operand could have effects, since C leaves the order unspecified.

use crate::sir::{self, *};
use simc_sema::builtins::Builtin;
use simc_sema::hir::{self, ClassId, Hir, ScopeId, ScopeKind, VarId, VarKind};
use simc_syntax::ast::{self, AssignOp};
use simc_syntax::SourceFile;
use std::collections::{HashMap, HashSet};

pub fn lower(hir: &Hir, module: &str, file: &SourceFile) -> Module {
    let mut l = Lowerer {
        hir,
        file,
        m: Module {
            name: module.to_string(),
            source: file.name.clone(),
            structs: Vec::new(),
            classes: Vec::new(),
            functions: Vec::new(),
            texts: Vec::new(),
            main: None,
            c_functions: Vec::new(),
            exports: Vec::new(),
            describe: Describe::default(),
        },
        captured: HashSet::new(),
        has_nested: HashSet::new(),
        heap_units: HashSet::new(),
        unit_struct: HashMap::new(),
        frame_mode: HashMap::new(),
        var_field: HashMap::new(),
        proc_func: Vec::new(),
        switch_func: Vec::new(),
        text_pool: HashMap::new(),
        label_index: HashMap::new(),
        label_getter: HashMap::new(),
        unwind_units: HashSet::new(),
        detaching: HashSet::new(),
        system_field: HashMap::new(),
    };
    l.analyse();
    l.layout();
    l.declare_functions();
    l.declare_exports();
    l.declare_describe();
    l.lower_all();
    l.m
}

struct Lowerer<'h> {
    hir: &'h Hir,
    file: &'h SourceFile,
    m: Module,
    /// Variables of a procedure, block or the main block used from another
    /// function.
    captured: HashSet<VarId>,
    /// Units with nested procedures, classes or block units, which need a
    /// frame.
    has_nested: HashSet<ScopeId>,
    /// Units whose frames objects may keep alive: those enclosing a class
    /// declaration.
    heap_units: HashSet<ScopeId>,
    /// The frame struct of a procedure or main block, or a class's struct.
    unit_struct: HashMap<ScopeId, StructId>,
    frame_mode: HashMap<ScopeId, FrameMode>,
    /// Field index of a variable in its unit's struct.
    var_field: HashMap<VarId, usize>,
    proc_func: Vec<FuncId>,
    switch_func: Vec<FuncId>,
    /// The constant of each occurrence of a string, by its position, since
    /// different occurrences reference different text frames (3.7).
    text_pool: HashMap<(u32, u32, Vec<u8>), usize>,
    /// Index of each label reached by unwinding, among those of its unit.
    label_index: HashMap<hir::LabelId, u32>,
    /// For a label matching a virtual label, the function giving its label
    /// value, bound to the virtual's slot.
    label_getter: HashMap<hir::LabelId, FuncId>,
    /// Units with an unwind point: those with labels in `label_index`.
    unwind_units: HashSet<ScopeId>,
    /// Classes whose objects detach, so that objects of every class with
    /// one of them in its prefix chain need a stack of their own.
    detaching: HashSet<ClassId>,
    /// Field index of the system in the frame of a block heading one.
    system_field: HashMap<ScopeId, usize>,
}

/// The unit a class is declared in, as the head of the quasi-parallel system
/// its objects belong to.
#[derive(Clone, Copy)]
enum Head {
    Program,
    /// A block declaring classes.
    Frame(ScopeId),
    /// A prefixed block, or a class prefixing one: a head if the object is
    /// a prefixed block.
    Block,
    /// A procedure body or another class: its objects are independent
    /// components, in no system.
    None,
}

/// Per-function lowering state.
struct Fx {
    f: Function,
    cur: BlockId,
    unit: ScopeId,
    /// Variables of this unit that live in C locals or parameters.
    var_place: HashMap<VarId, Place>,
    temps: HashSet<LocalId>,
    /// Pointer to this unit's own frame or object.
    own: Option<Value>,
    /// Pointer to the enclosing unit's frame or object.
    parent: Option<Value>,
    /// For a class body: the `sim_object *` parameter.
    obj: Option<Value>,
    /// The block each label of this function starts.
    label_blocks: HashMap<hir::LabelId, BlockId>,
    /// For a class body with an unwind point: where it runs the body of the
    /// next prefix level, which a jump into a later level unwinds to.
    inner_block: Option<BlockId>,
    /// The units entered in this function, outermost first, each with its
    /// unwind record if it has one.
    units: Vec<(ScopeId, Option<LocalId>)>,
}

impl Fx {
    fn block(&mut self) -> &mut sir::Block {
        &mut self.f.blocks[self.cur]
    }

    fn emit(&mut self, s: Stmt) {
        if self.f.blocks[self.cur].term.is_none() {
            self.block().stmts.push(s);
        }
    }

    fn new_block(&mut self) -> BlockId {
        self.f.blocks.push(sir::Block::default());
        self.f.blocks.len() - 1
    }

    fn terminate(&mut self, t: Term) {
        if self.f.blocks[self.cur].term.is_none() {
            self.block().term = Some(t);
        }
    }

    fn switch_to(&mut self, b: BlockId) {
        self.cur = b;
    }

    fn local(&mut self, name: impl Into<String>, ty: Ty) -> LocalId {
        self.f.locals.push(Local { name: name.into(), ty });
        self.f.locals.len() - 1
    }

    fn label_block(&mut self, l: hir::LabelId) -> BlockId {
        if let Some(&b) = self.label_blocks.get(&l) {
            return b;
        }
        let b = self.new_block();
        self.label_blocks.insert(l, b);
        b
    }

    fn temp(&mut self, ty: Ty) -> LocalId {
        let n = self.temps.len() + 1;
        let l = self.local(format!("_t{}", n), ty);
        self.temps.insert(l);
        l
    }

    fn is_stable(&self, v: &Value) -> bool {
        v.is_stable() || matches!(v, Value::Use(Place::Local(l)) if self.temps.contains(l))
    }

    fn spill(&mut self, v: Value, ty: Ty) -> Value {
        if self.is_stable(&v) {
            return v;
        }
        let t = self.temp(ty);
        self.emit(Stmt::Assign(Place::Local(t), v));
        Value::use_local(t)
    }
}

/// The left part of an assignment, evaluated before the right part (4.1).
enum Dest {
    /// Evaluated when stored into, since nothing evaluated in between can
    /// change it.
    Late,
    /// The address of the variable, a `void *`.
    Addr(Value),
    /// A name parameter, located by its thunk in what this `void **`
    /// points to; null when not located.
    Name(Value),
    /// A text expression, for a text value assignment, in a local.
    Text(LocalId),
}

fn rt(name: &'static str, args: Vec<Value>) -> Value {
    Value::Runtime { name, args }
}

impl<'h> Lowerer<'h> {
    // ---- Analysis ----------------------------------------------------

    fn analyse(&mut self) {
        for p in &self.hir.procs {
            self.has_nested.insert(self.hir.unit(p.parent));
        }
        for c in &self.hir.classes {
            let mut u = Some(self.hir.unit(c.parent));
            self.has_nested.insert(u.unwrap());
            while let Some(k) = u {
                self.heap_units.insert(k);
                u = self.hir.parent_unit(k);
            }
        }
        // A procedure passed to C may be called after the call returns, so
        // the frames around it go on the heap.
        let mut to_c = Vec::new();
        to_c_units(self.hir, &mut to_c);
        for u in to_c {
            let mut u = Some(u);
            while let Some(k) = u {
                self.heap_units.insert(k);
                u = self.hir.parent_unit(k);
            }
        }
        for (s, sc) in self.hir.scopes.iter().enumerate() {
            if sc.kind == ScopeKind::Block && sc.unit == s {
                self.has_nested.insert(self.hir.parent_unit(s).unwrap());
            }
        }
        let mut uses = Uses {
            hir: self.hir,
            vars: Vec::new(),
            nonlocal: HashSet::new(),
            thunk_units: Vec::new(),
            detaching: HashSet::new(),
        };
        uses.stmts(&self.hir.main_body, self.hir.main);
        for p in &self.hir.procs {
            uses.stmts(&p.body, p.scope);
        }
        for c in &self.hir.classes {
            uses.stmts(&c.body, c.scope);
        }
        for a in &self.hir.arrays {
            let func = self.hir.scopes[self.hir.vars[a.var].scope].func;
            for (lo, hi) in &a.bounds {
                uses.expr(lo, func);
                uses.expr(hi, func);
            }
        }
        for sw in &self.hir.switches {
            self.has_nested.insert(self.hir.unit(sw.scope));
            for e in &sw.elems {
                uses.expr(e, ELSEWHERE);
            }
        }
        let Uses { vars, nonlocal, thunk_units, detaching, .. } = uses;
        self.detaching = detaching;
        self.has_nested.extend(thunk_units);
        for (var, from) in vars {
            let vu = self.hir.vars[var].unit;
            if self.hir.scopes[vu].func != from && !matches!(self.hir.scopes[vu].kind, ScopeKind::Class(_)) {
                self.captured.insert(var);
            }
        }
        // A unit with labels reached by unwinding gets a frame to identify
        // its activation, and keeps all its variables there, where they
        // survive the `longjmp`.
        let mut nonlocal: Vec<hir::LabelId> = nonlocal.into_iter().collect();
        // A virtual label is reached through its object, by unwinding.
        nonlocal.extend((0..self.hir.labels.len()).filter(|&l| self.hir.labels[l].virt.is_some()));
        nonlocal.sort();
        nonlocal.dedup();
        for l in nonlocal {
            let u = self.hir.unit(self.hir.labels[l].scope);
            let n = self.label_index.iter().filter(|(&k, _)| self.hir.unit(self.hir.labels[k].scope) == u).count();
            self.label_index.insert(l, n as u32 + 1);
            self.unwind_units.insert(u);
        }
        // A jump into a later prefix level unwinds to the innermost level
        // running, so every level before one with labels is an unwind point.
        for c in 0..self.hir.classes.len() {
            let scope = self.hir.classes[c].scope;
            if self.unwind_units.contains(&scope) {
                for k in self.hir.chain(c) {
                    let ks = self.hir.classes[k].scope;
                    if !self.hir.imported(ks) {
                        self.unwind_units.insert(ks);
                    }
                }
            }
        }
        for &u in &self.unwind_units {
            self.has_nested.insert(u);
            for (v, var) in self.hir.vars.iter().enumerate() {
                if var.unit == u && !matches!(self.hir.scopes[u].kind, ScopeKind::Class(_)) {
                    self.captured.insert(v);
                }
            }
        }
    }

    fn sir_ty(&self, t: hir::Ty) -> Ty {
        match t {
            hir::Ty::Int => Ty::Int,
            hir::Ty::Real => Ty::Real,
            hir::Ty::Bool => Ty::Bool,
            hir::Ty::Char => Ty::Char,
            hir::Ty::Text => Ty::Text,
            hir::Ty::Ref(Some(c)) => Ty::Ptr(self.unit_struct[&self.hir.classes[c].scope]),
            hir::Ty::Ref(None) => Ty::Object,
            hir::Ty::Array(_) => Ty::Array,
            hir::Ty::Label => Ty::Label,
            hir::Ty::Proc(_) => Ty::Closure,
            hir::Ty::Void => Ty::Void,
        }
    }

    /// The SIR type of a variable's storage: a thunk for a name parameter.
    fn var_ty(&self, v: VarId) -> Ty {
        let var = &self.hir.vars[v];
        if var.kind == VarKind::Param(hir::ParamMode::Name) {
            Ty::Name
        } else {
            self.sir_ty(var.ty)
        }
    }

    fn unit_name(&self, u: ScopeId) -> String {
        match self.hir.scopes[u].kind {
            ScopeKind::Proc(p) => self.hir.procs[p].c_name.clone(),
            ScopeKind::Class(c) => self.hir.classes[c].c_name.clone(),
            _ => "main".to_string(),
        }
    }

    /// Allocates the frame and class structs.
    fn layout(&mut self) {
        let m = self.m.name.clone();
        // Ids first, since fields refer to other structs.
        for (i, c) in self.hir.classes.iter().enumerate() {
            let id = self.m.structs.len();
            let p = self.prefix(c.scope);
            self.m.structs.push(StructDef { name: format!("{}__{}", p, c.c_name), class: Some(i), fields: Vec::new() });
            self.unit_struct.insert(c.scope, id);
        }
        let frame_units: Vec<ScopeId> = (0..self.hir.scopes.len())
            .filter(|&s| {
                let sc = &self.hir.scopes[s];
                let kind_ok = match sc.kind {
                    ScopeKind::Main | ScopeKind::Proc(_) => true,
                    ScopeKind::Block => sc.unit == s,
                    _ => false,
                };
                kind_ok && self.has_nested.contains(&s) && !self.hir.imported(s)
            })
            .collect();
        let mut blocks_in: HashMap<ScopeId, usize> = HashMap::new();
        for &u in &frame_units {
            let id = self.m.structs.len();
            let name = match self.hir.scopes[u].kind {
                ScopeKind::Block => {
                    let func = self.hir.scopes[u].func;
                    let k = blocks_in.entry(func).or_insert(0);
                    *k += 1;
                    format!("{}_frame__{}__b{}", m, self.unit_name(func), k)
                }
                _ => format!("{}_frame__{}", m, self.unit_name(u)),
            };
            self.m.structs.push(StructDef { name, class: None, fields: Vec::new() });
            self.unit_struct.insert(u, id);
            // The main block outlives every object, so its frame may stay
            // on the stack.
            let heap = self.heap_units.contains(&u) && self.hir.scopes[u].kind != ScopeKind::Main;
            self.frame_mode.insert(u, if heap { FrameMode::Heap(id) } else { FrameMode::Stack(id) });
        }
        let mut system_frames = HashSet::new();
        for i in 0..self.hir.classes.len() {
            if let (true, Head::Frame(u)) = (self.may_detach(i), self.head(i)) {
                system_frames.insert(u);
            }
        }
        // Fields.
        for u in frame_units {
            let st = self.unit_struct[&u];
            // A module's top level has no frame, so nothing to link to.
            let outer = self.hir.parent_unit(u).and_then(|p| self.unit_struct.get(&p).copied());
            let mut fields = vec![("_outer".to_string(), FieldKind::Outer(outer))];
            if system_frames.contains(&u) {
                self.system_field.insert(u, fields.len());
                fields.push(("_sys".to_string(), FieldKind::System));
            }
            for (v, var) in self.hir.vars.iter().enumerate() {
                if var.unit == u && self.captured.contains(&v) {
                    self.var_field.insert(v, fields.len());
                    fields.push((var.c_name.clone(), FieldKind::Value(self.var_ty(v))));
                }
            }
            self.m.structs[st].fields = fields;
        }
        for c in &self.hir.classes {
            let st = self.unit_struct[&c.scope];
            let first = match c.prefix {
                Some(p) => ("_p".to_string(), FieldKind::Prefix(self.unit_struct[&self.hir.classes[p].scope])),
                None => ("_h".to_string(), FieldKind::Header),
            };
            let mut fields = vec![first];
            if c.block {
                let outer = self.unit_struct.get(&self.hir.unit(c.parent)).copied();
                fields.push(("_block_outer".to_string(), FieldKind::Outer(outer)));
            }
            for (v, var) in self.hir.vars.iter().enumerate() {
                if var.unit == c.scope {
                    self.var_field.insert(v, fields.len());
                    fields.push((var.c_name.clone(), FieldKind::Value(self.sir_ty(var.ty))));
                }
            }
            self.m.structs[st].fields = fields;
            self.m.classes.push(ClassLayout {
                name: c.name.clone(),
                desc: format!("{}_class__{}", self.prefix(c.scope), c.c_name),
                st,
                prefix: c.prefix,
                depth: c.depth,
                body: 0,
                ctor: 0,
                vtable: Vec::new(),
                may_detach: self.may_detach(self.m.classes.len()),
                block: c.block,
                linkage: self.linkage(c.scope),
            });
        }
    }

    fn placeholder(&mut self, name: String, kind: FuncKind, line: u32) -> FuncId {
        self.m.functions.push(Function {
            name,
            kind,
            env: None,
            params: Vec::new(),
            result: Ty::Void,
            locals: Vec::new(),
            frame: FrameMode::None,
            self_local: None,
            blocks: Vec::new(),
            line,
            unwind: false,
            linkage: Linkage::Local,
        });
        self.m.functions.len() - 1
    }

    fn declare_functions(&mut self) {
        let m = self.m.name.clone();
        for p in &self.hir.procs {
            let line = self.src_line(p.span);
            let f = self.placeholder(format!("{}__{}", self.prefix(p.scope), p.c_name), FuncKind::Proc, line);
            self.m.functions[f].linkage = self.linkage(p.scope);
            self.proc_func.push(f);
        }
        for (i, c) in self.hir.classes.iter().enumerate() {
            let line = self.src_line(c.span);
            let p = self.prefix(c.scope);
            let body = self.placeholder(
                format!("{}_body__{}", p, c.c_name),
                FuncKind::ClassBody { class: i, level: c.depth },
                line,
            );
            let ctor = self.placeholder(format!("{}_new__{}", p, c.c_name), FuncKind::Ctor(i), line);
            self.m.functions[body].linkage = self.linkage(c.scope);
            self.m.functions[ctor].linkage = self.linkage(c.scope);
            self.m.classes[i].body = body;
            self.m.classes[i].ctor = ctor;
        }
        for sw in &self.hir.switches {
            let line = self.src_line(sw.span);
            let f = self.placeholder(format!("{}_switch__{}", m, sw.c_name), FuncKind::Proc, line);
            self.switch_func.push(f);
        }
        for (l, lb) in self.hir.labels.iter().enumerate() {
            if lb.virt.is_some() && !self.hir.imported(lb.scope) {
                let line = self.src_line(lb.span);
                let f = self.placeholder(format!("{}_label{}__{}", m, l, lb.name), FuncKind::Proc, line);
                self.label_getter.insert(l, f);
            }
        }
        for (i, c) in self.hir.classes.iter().enumerate() {
            let mut vtable = vec![None; c.n_slots as usize];
            // The innermost declaration matching each virtual binds it.
            for k in self.hir.chain(i) {
                let scope = self.hir.classes[k].scope;
                for (p, pr) in self.hir.procs.iter().enumerate() {
                    if let (Some(v), true) = (pr.virt, pr.parent == scope) {
                        vtable[self.hir.virtuals[v].slot as usize] = Some(self.proc_func[p]);
                    }
                }
                for (sw, s) in self.hir.switches.iter().enumerate() {
                    if let (Some(v), true) = (s.virt, s.scope == scope) {
                        vtable[self.hir.virtuals[v].slot as usize] = Some(self.switch_func[sw]);
                    }
                }
                for (l, lb) in self.hir.labels.iter().enumerate() {
                    if let (Some(v), true, Some(&f)) = (lb.virt, lb.scope == scope, self.label_getter.get(&l)) {
                        vtable[self.hir.virtuals[v].slot as usize] = Some(f);
                    }
                }
            }
            self.m.classes[i].vtable = vtable;
        }
        if !self.hir.is_module {
            self.m.main = Some(self.placeholder(format!("{}_main", m), FuncKind::Main, 1));
        }
    }

    /// The functions C programs call for what the module exports: named
    /// `MODULE_PROC`, `MODULE_CLASS_new` and `MODULE_CLASS_PROC`.
    fn declare_exports(&mut self) {
        let m = self.m.name.clone();
        let ety = |l: &Self, t: hir::Ty| match t {
            hir::Ty::Void => ExportTy::Void,
            hir::Ty::Int => ExportTy::Long,
            hir::Ty::Real => ExportTy::Double,
            hir::Ty::Bool => ExportTy::Bool,
            hir::Ty::Char => ExportTy::Char,
            hir::Ty::Text => ExportTy::Text,
            hir::Ty::Ref(Some(c)) => ExportTy::Handle(l.unit_struct[&l.hir.classes[c].scope]),
            _ => unreachable!("the checker allows only these"),
        };
        let params = |l: &Self, vs: &[VarId]| -> Vec<(String, ExportTy)> {
            vs.iter().map(|&v| (l.hir.vars[v].name.clone(), ety(l, l.hir.vars[v].ty))).collect()
        };
        for e in self.hir.exports.clone() {
            match e {
                hir::Export::Proc(p) => {
                    let pr = &self.hir.procs[p];
                    self.m.exports.push(ExportFn {
                        name: format!("{}_{}", m, pr.name),
                        call: ExportCall::Proc(self.proc_func[p]),
                        params: params(self, &pr.params),
                        result: ety(self, pr.result),
                    });
                }
                hir::Export::Class(c) => {
                    let cl = &self.hir.classes[c];
                    let st = self.unit_struct[&cl.scope];
                    let chain: Vec<VarId> = self.hir.chain(c).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
                    self.m.exports.push(ExportFn {
                        name: format!("{}_{}_new", m, cl.name),
                        call: ExportCall::New(self.m.classes[c].ctor),
                        params: params(self, &chain),
                        result: ExportTy::Handle(st),
                    });
                    let methods: Vec<hir::Method> =
                        self.hir.export_methods.iter().filter(|(k, _)| *k == c).map(|(_, m)| *m).collect();
                    for method in methods {
                        let (name, call, ps, result) = match method {
                            hir::Method::Proc(p) => {
                                let pr = &self.hir.procs[p];
                                (pr.name.clone(), ExportCall::Method { f: self.proc_func[p], st }, pr.params.clone(), pr.result)
                            }
                            hir::Method::Virtual(v) => {
                                let vr = &self.hir.virtuals[v];
                                let call = ExportCall::Virtual {
                                    slot: vr.slot,
                                    params: vr.params.iter().map(|&p| self.var_ty(p)).collect(),
                                    result: self.sir_ty(vr.result),
                                };
                                (vr.name.clone(), call, vr.params.clone(), vr.result)
                            }
                        };
                        let mut all = vec![("self".to_string(), ExportTy::Handle(st))];
                        all.extend(params(self, &ps));
                        self.m.exports.push(ExportFn {
                            name: format!("{}_{}_{}", m, cl.name, name),
                            call,
                            params: all,
                            result: ety(self, result),
                        });
                    }
                }
            }
        }
    }


    /// A type as the run time describes it.
    fn desc_ty(&self, t: hir::Ty) -> DescTy {
        let elem = |e: hir::Elem| match e {
            hir::Elem::Int => DescTy::Int,
            hir::Elem::Real => DescTy::Real,
            hir::Elem::Bool => DescTy::Bool,
            hir::Elem::Char => DescTy::Char,
            hir::Elem::Text => DescTy::Text,
            hir::Elem::Ref(c) => DescTy::Ref(c),
        };
        match t {
            hir::Ty::Int => DescTy::Int,
            hir::Ty::Real => DescTy::Real,
            hir::Ty::Bool => DescTy::Bool,
            hir::Ty::Char => DescTy::Char,
            hir::Ty::Text => DescTy::Text,
            hir::Ty::Ref(c) => DescTy::Ref(c),
            hir::Ty::Array(e) => DescTy::Array { elem: Box::new(elem(e)), dims: 0 },
            hir::Ty::Label => DescTy::Label,
            hir::Ty::Proc(s) => {
                let sig = &self.hir.sigs[s];
                DescTy::Procedure(Box::new(self.desc_sig(&sig.params, sig.result)))
            }
            hir::Ty::Void => DescTy::Void,
        }
    }

    fn desc_sig(&self, params: &[VarId], result: hir::Ty) -> DescSig {
        DescSig {
            params: params
                .iter()
                .map(|&v| {
                    let var = &self.hir.vars[v];
                    let mode = match var.kind {
                        VarKind::Param(hir::ParamMode::Name) => DescMode::Name,
                        VarKind::Param(hir::ParamMode::Ref) => DescMode::Reference,
                        _ => DescMode::Value,
                    };
                    DescParam { name: var.name.clone(), ty: self.desc_ty(var.ty), mode }
                })
                .collect(),
            result: self.desc_ty(result),
        }
    }

    fn desc_flags(&self, class: hir::ClassId, name: &str) -> u32 {
        let has = |m: &HashMap<hir::ClassId, HashSet<String>>| m.get(&class).is_some_and(|s| s.contains(name));
        (if has(&self.hir.hidden) { DESC_HIDDEN } else { 0 }) | (if has(&self.hir.protected) { DESC_PROTECTED } else { 0 })
    }

    /// What a module describes of its top level: every class and procedure
    /// declared there, with each class's variables, procedures and virtual
    /// procedures.
    fn declare_describe(&mut self) {
        if !self.hir.is_module {
            return;
        }
        let top = self.hir.main;
        let mut d = Describe::default();
        for (p, pr) in self.hir.procs.iter().enumerate() {
            if pr.parent == top && pr.external.is_none() {
                d.procs.push(DescProc {
                    name: pr.name.clone(),
                    flags: 0,
                    sig: self.desc_sig(&pr.params, pr.result),
                    call: DescCall::Proc(self.proc_func[p]),
                });
            }
        }
        for (c, cl) in self.hir.classes.iter().enumerate() {
            if cl.parent != top || cl.block {
                continue;
            }
            let chain: Vec<VarId> = self.hir.chain(c).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
            let ctor = DescProc {
                name: "new".to_string(),
                flags: 0,
                sig: self.desc_sig(&chain, hir::Ty::Ref(Some(c))),
                call: DescCall::Ctor(self.m.classes[c].ctor),
            };
            let mut methods = Vec::new();
            for &v in &cl.virtuals {
                let vr = &self.hir.virtuals[v];
                if vr.kind != hir::VirtKind::Proc {
                    continue;
                }
                methods.push(DescProc {
                    name: vr.name.clone(),
                    flags: self.desc_flags(c, &vr.name),
                    sig: self.desc_sig(&vr.params, vr.result),
                    call: DescCall::Virtual {
                        slot: vr.slot,
                        params: vr.params.iter().map(|&p| self.var_ty(p)).collect(),
                        result: self.sir_ty(vr.result),
                    },
                });
            }
            for (p, pr) in self.hir.procs.iter().enumerate() {
                if pr.parent != cl.scope || pr.external.is_some() {
                    continue;
                }
                match pr.virt {
                    // A match of a virtual of this class is the virtual.
                    Some(v) if self.hir.virtuals[v].class == c => continue,
                    Some(v) => {
                        let vr = &self.hir.virtuals[v];
                        methods.push(DescProc {
                            name: pr.name.clone(),
                            flags: self.desc_flags(c, &pr.name),
                            sig: self.desc_sig(&pr.params, pr.result),
                            call: DescCall::Virtual {
                                slot: vr.slot,
                                params: vr.params.iter().map(|&p| self.var_ty(p)).collect(),
                                result: self.sir_ty(vr.result),
                            },
                        });
                    }
                    None => methods.push(DescProc {
                        name: pr.name.clone(),
                        flags: self.desc_flags(c, &pr.name),
                        sig: self.desc_sig(&pr.params, pr.result),
                        call: DescCall::Method(self.proc_func[p]),
                    }),
                }
            }
            let st = self.unit_struct[&cl.scope];
            let attrs = cl
                .attrs
                .iter()
                .filter(|&&v| matches!(self.hir.vars[v].kind, VarKind::Local | VarKind::Param(_)) && self.var_field.contains_key(&v))
                .map(|&v| {
                    let var = &self.hir.vars[v];
                    DescAttr { name: var.name.clone(), flags: self.desc_flags(c, &var.name), ty: self.desc_ty(var.ty), st, field: self.var_field[&v] }
                })
                .collect();
            d.classes.push(DescClass { class: c, ctor, methods, attrs });
        }
        self.m.describe = d;
    }

    fn text_const(&mut self, t: &[u8], at: simc_syntax::Span) -> usize {
        let key = (at.lo, at.hi, t.to_vec());
        if let Some(&i) = self.text_pool.get(&key) {
            return i;
        }
        let i = self.m.texts.len();
        self.m.texts.push(t.to_vec());
        self.text_pool.insert(key, i);
        i
    }

    // ---- Functions ---------------------------------------------------

    fn new_fx(&self, id: FuncId, unit: ScopeId) -> Fx {
        let old = &self.m.functions[id];
        let f = Function {
            name: old.name.clone(),
            kind: old.kind,
            env: None,
            params: Vec::new(),
            result: Ty::Void,
            locals: Vec::new(),
            frame: FrameMode::None,
            self_local: None,
            blocks: vec![sir::Block::default()],
            line: old.line,
            unwind: false,
            linkage: old.linkage,
        };
        Fx {
            f,
            cur: 0,
            unit,
            var_place: HashMap::new(),
            temps: HashSet::new(),
            own: None,
            parent: None,
            obj: None,
            label_blocks: HashMap::new(),
            inner_block: None,
            units: vec![(unit, None)],
        }
    }

    fn finish(&mut self, id: FuncId, mut fx: Fx, ret: Option<Value>) {
        fx.terminate(Term::Return(ret));
        // Blocks left open after a jump elsewhere are unreachable.
        for b in &mut fx.f.blocks {
            if b.term.is_none() {
                b.term = Some(Term::Return(None));
            }
        }
        self.m.functions[id] = fx.f;
    }

    /// Sets up a procedure or main block's frame and variable places.
    fn enter_unit(&self, fx: &mut Fx, params: &[VarId]) {
        let u = fx.unit;
        let mode = self.frame_mode.get(&u).copied().unwrap_or(FrameMode::None);
        fx.f.frame = mode;
        if let FrameMode::Stack(st) | FrameMode::Heap(st) = mode {
            let l = fx.local("_frame", Ty::Ptr(st));
            fx.f.self_local = Some(l);
            fx.own = Some(Value::use_local(l));
            if fx.parent.is_some() {
                fx.emit(Stmt::Assign(
                    Place::Field { base: Box::new(Value::use_local(l)), st, field: 0 },
                    Value::Use(Place::Env),
                ));
            }
        }
        for (i, &p) in params.iter().enumerate() {
            let var = &self.hir.vars[p];
            fx.f.params.push((var.c_name.clone(), self.var_ty(p)));
            if self.captured.contains(&p) {
                let place = self.unit_var_place(fx, p);
                fx.emit(Stmt::Assign(place, Value::Use(Place::Param(i))));
            } else {
                fx.var_place.insert(p, Place::Param(i));
            }
        }
        for (v, var) in self.hir.vars.iter().enumerate() {
            if var.unit == u && !matches!(var.kind, VarKind::Param(_)) && !self.captured.contains(&v) {
                let l = fx.local(var.c_name.clone(), self.sir_ty(var.ty));
                fx.var_place.insert(v, Place::Local(l));
            }
        }
    }

    fn lower_all(&mut self) {
        if let Some(main) = self.m.main {
            let mut fx = self.new_fx(main, self.hir.main);
            self.enter_unit(&mut fx, &[]);
            // The system files first; what is left in sysout at the end.
            let env_call = |l: &Self, p: Option<hir::ProcId>| {
                p.map(|p| Stmt::Eval(Value::Call { f: l.proc_func[p], env: Some(Box::new(Value::Null)), args: Vec::new() }))
            };
            if let Some(s) = env_call(self, self.hir.sys_start) {
                fx.emit(s);
            }
            self.make_arrays(&mut fx, self.hir.main);
            self.unwind_point(&mut fx);
            self.stmts(&mut fx, &self.hir.main_body);
            self.leave_unit(&mut fx);
            if let Some(s) = env_call(self, self.hir.sys_stop) {
                fx.emit(s);
            }
            self.finish(main, fx, None);
        }

        for (i, p) in self.hir.procs.iter().enumerate() {
            let id = self.proc_func[i];
            let mut fx = self.new_fx(id, p.scope);
            let parent_unit = self.hir.unit(p.parent);
            if p.virt.is_some() {
                fx.f.env = Some(Ty::Object);
                fx.parent = Some(self.cast_ptr(Value::Use(Place::Env), self.unit_struct[&parent_unit]));
            } else {
                fx.f.env = Some(self.env_ty(parent_unit));
                fx.parent = (!self.is_module_unit(parent_unit)).then_some(Value::Use(Place::Env));
            }
            fx.f.result = self.sir_ty(p.result);
            if self.hir.imported(p.scope) || p.external.is_some() {
                fx.f.params = p.params.iter().map(|&v| (self.hir.vars[v].c_name.clone(), self.var_ty(v))).collect();
                fx.f.linkage = Linkage::Import;
                self.m.functions[id] = fx.f;
                continue;
            }
            self.enter_unit(&mut fx, &p.params);
            self.unwind_point(&mut fx);
            self.stmts(&mut fx, &p.body);
            self.leave_unit(&mut fx);
            let ret = p.result_var.map(|rv| Value::Use(self.var_place(&mut fx, rv, p.scope)));
            self.finish(id, fx, ret);
        }

        for (i, c) in self.hir.classes.iter().enumerate() {
            if self.hir.imported(c.scope) {
                self.declare_imported_class(i, c);
                continue;
            }
            self.lower_class_body(i, c);
            self.lower_ctor(i, c);
        }

        for (i, sw) in self.hir.switches.iter().enumerate() {
            if !self.hir.imported(sw.scope) {
                self.lower_switch(i, sw);
            }
        }
        let mut getters: Vec<(hir::LabelId, FuncId)> = self.label_getter.iter().map(|(&l, &f)| (l, f)).collect();
        getters.sort();
        for (l, f) in getters {
            self.lower_label_getter(l, f);
        }
    }

    /// The label value of a label matching a virtual label, in the object
    /// the function is called for.
    fn lower_label_getter(&mut self, l: hir::LabelId, id: FuncId) {
        let u = self.hir.unit(self.hir.labels[l].scope);
        let mut fx = self.new_fx(id, u);
        fx.f.env = Some(Ty::Ptr(self.unit_struct[&u]));
        fx.f.result = Ty::Label;
        fx.own = Some(Value::Use(Place::Env));
        let v = Value::Label { frame: Box::new(Value::Use(Place::Env)), index: self.label_code(l) };
        fx.terminate(Term::Return(Some(v)));
        self.m.functions[id] = fx.f;
    }

    /// The signatures of an imported class's body and constructor, which
    /// its module defines.
    fn declare_imported_class(&mut self, i: ClassId, c: &hir::Class) {
        let body = self.m.classes[i].body;
        self.m.functions[body].params = vec![("_obj".into(), Ty::Object)];
        self.m.functions[body].blocks.clear();
        let ctor = self.m.classes[i].ctor;
        let st = self.unit_struct[&c.scope];
        let env = self.env_ty(self.hir.unit(c.parent));
        let params = self
            .hir
            .chain(i)
            .iter()
            .flat_map(|&k| self.hir.classes[k].params.clone())
            .map(|v| (self.hir.vars[v].c_name.clone(), self.sir_ty(self.hir.vars[v].ty)))
            .collect();
        let f = &mut self.m.functions[ctor];
        f.env = Some(env);
        f.result = Ty::Ptr(st);
        f.params = params;
    }

    /// The prefix of the generated names of what scope `s` declares: the
    /// name of the module whose source it is in.
    fn prefix(&self, s: ScopeId) -> String {
        self.hir.modules[self.hir.scopes[s].module].name.clone()
    }

    /// How the functions and descriptor of what scope `s` declares are
    /// linked: imported from their module, exported from a module compiled
    /// here, or local to a program.
    fn linkage(&self, s: ScopeId) -> Linkage {
        if self.hir.imported(s) {
            Linkage::Import
        } else if self.hir.is_module {
            Linkage::Export
        } else {
            Linkage::Local
        }
    }

    fn is_module_unit(&self, u: ScopeId) -> bool {
        matches!(self.hir.scopes[u].kind, ScopeKind::Module(_))
    }

    /// The type of the environment parameter of what unit `u` declares: a
    /// pointer to its frame or object, or nothing much at a module's top
    /// level, which has no frame.
    fn env_ty(&self, u: ScopeId) -> Ty {
        match self.unit_struct.get(&u) {
            Some(&st) if !self.is_module_unit(u) => Ty::Ptr(st),
            // A module's top level, or a frame of an imported module, laid
            // out only there: what is declared in it cannot be called here.
            _ => Ty::Opaque,
        }
    }

    /// The environment for a procedure or class declared in unit `decl`,
    /// found through `via`, typed as `decl`'s frame or object.
    fn env_for(&self, fx: &Fx, via: ScopeId, decl: ScopeId) -> Value {
        if self.is_module_unit(decl) {
            return Value::Null;
        }
        let v = self.unit_ptr(fx, via);
        if via == decl {
            v
        } else {
            self.cast_ptr(v, self.unit_struct[&decl])
        }
    }

    /// A switch as a function from the subscript to a label value, with
    /// the switch's unit as environment.
    fn lower_switch(&mut self, i: hir::SwitchId, sw: &hir::Switch) {
        let id = self.switch_func[i];
        let u = self.hir.unit(sw.scope);
        let mut fx = self.new_fx(id, u);
        let st = self.unit_struct[&u];
        fx.f.env = Some(Ty::Ptr(st));
        fx.f.params.push(("_i".into(), Ty::Int));
        fx.f.result = Ty::Label;
        fx.own = Some(Value::Use(Place::Env));
        fx.parent = self.hir.parent_unit(u).map(|_| self.outer_of(Value::Use(Place::Env), u));
        let n = sw.elems.len() as i64;
        let k = rt("sim_switch_index", vec![Value::Use(Place::Param(0)), Value::Int(n)]);
        let targets: Vec<BlockId> = sw.elems.iter().map(|_| fx.new_block()).collect();
        fx.terminate(Term::Switch(k, targets.clone()));
        for (e, b) in sw.elems.iter().zip(targets) {
            fx.switch_to(b);
            let v = self.expr(&mut fx, e);
            fx.terminate(Term::Return(Some(v)));
        }
        self.m.functions[id] = fx.f;
    }

    /// Sets up the unwind point of the current unit if it has one: the
    /// record is pushed, and a jump back to it dispatches on the label.
    fn unwind_point(&self, fx: &mut Fx) {
        let u = fx.unit;
        if !self.unwind_units.contains(&u) {
            return;
        }
        let buf = fx.local(format!("_unwind{}", fx.f.locals.len()), Ty::Unwind);
        fx.f.unwind = true;
        fx.units.last_mut().unwrap().1 = Some(buf);
        let frame = fx.own.clone().expect("unwind point in a unit without frame");
        let level = self.unit_level(u) as i64;
        fx.emit(Stmt::Eval(rt("sim_unwind_push", vec![Value::AddrOf(Place::Local(buf)), frame, Value::Int(level)])));
        let (normal, resume) = (fx.new_block(), fx.new_block());
        fx.terminate(Term::Setjmp { buf, normal, resume });
        fx.switch_to(resume);
        let mut labels: Vec<(u32, hir::LabelId)> = self
            .label_index
            .iter()
            .filter(|(&l, _)| self.hir.unit(self.hir.labels[l].scope) == u)
            .map(|(&l, &i)| (i, l))
            .collect();
        labels.sort();
        let targets = self.index_targets(fx, &labels);
        fx.terminate(Term::Switch(rt("sim_label_index", vec![]), targets));
        fx.switch_to(normal);
    }

    /// The blocks to continue at, by label index: index 0 is the inner point
    /// of a class body, which other units do not have.
    fn index_targets(&self, fx: &mut Fx, labels: &[(u32, hir::LabelId)]) -> Vec<BlockId> {
        let inner = match fx.inner_block {
            Some(b) => b,
            None => {
                let b = fx.new_block();
                fx.f.blocks[b].term = Some(Term::Unreachable);
                b
            }
        };
        let mut targets = vec![inner];
        targets.extend(labels.iter().map(|&(_, l)| fx.label_block(l)));
        targets
    }

    /// The prefix level of a unit that is a class body, else 0.
    fn unit_level(&self, u: ScopeId) -> u32 {
        match self.hir.scopes[u].kind {
            ScopeKind::Class(c) => self.hir.classes[c].depth,
            _ => 0,
        }
    }

    /// The code of a label in a label value: its index, and above it the
    /// prefix level of its unit.
    fn label_code(&self, l: hir::LabelId) -> u32 {
        let u = self.hir.unit(self.hir.labels[l].scope);
        let index = self.label_index[&l];
        assert!(index < 1 << 16, "too many labels in one block");
        self.unit_level(u) << 16 | index
    }

    /// Pops the current unit's unwind record, on leaving it normally.
    fn leave_unit(&self, fx: &mut Fx) {
        if let Some((_, Some(buf))) = fx.units.last() {
            let buf = *buf;
            fx.emit(Stmt::Eval(rt("sim_unwind_pop", vec![Value::AddrOf(Place::Local(buf))])));
        }
    }

    fn lower_class_body(&mut self, i: ClassId, c: &hir::Class) {
        let id = self.m.classes[i].body;
        let st = self.unit_struct[&c.scope];
        let mut fx = self.new_fx(id, c.scope);
        fx.f.params.push(("_obj".into(), Ty::Object));
        let obj = Value::Use(Place::Param(0));
        let s = fx.local("_self", Ty::Ptr(st));
        fx.emit(Stmt::Assign(Place::Local(s), Value::Cast(Ty::Ptr(st), Box::new(obj.clone()))));
        fx.f.self_local = Some(s);
        fx.own = Some(Value::use_local(s));
        fx.parent = Some(self.outer_of(Value::use_local(s), c.scope));
        fx.obj = Some(obj.clone());
        self.make_arrays(&mut fx, c.scope);
        if self.unwind_units.contains(&c.scope) {
            fx.inner_block = Some(fx.new_block());
        }
        self.unwind_point(&mut fx);
        if fx.inner_block.is_some() {
            // A jump into a later level of the chain is on its way: skip to
            // the next level, or continue at the label in this one.
            let mut labels: Vec<(u32, hir::LabelId)> = self
                .label_index
                .iter()
                .filter(|(&l, _)| self.hir.unit(self.hir.labels[l].scope) == c.scope)
                .map(|(&l, &i)| (i, l))
                .collect();
            labels.sort();
            let run = fx.new_block();
            let mut targets = vec![run];
            targets.extend(self.index_targets(&mut fx, &labels));
            fx.terminate(Term::Switch(rt("sim_enter", vec![obj.clone(), Value::Int(c.depth as i64)]), targets));
            fx.switch_to(run);
        }
        self.stmts(&mut fx, &c.body);
        if !c.has_inner {
            self.inner_point(&mut fx, c.depth);
        }
        self.leave_unit(&mut fx);
        self.finish(id, fx, None);
    }

    /// Where a class body runs the body of the next prefix level.
    fn inner_point(&mut self, fx: &mut Fx, level: u32) {
        if let Some(b) = fx.inner_block {
            fx.terminate(Term::Jump(b));
            fx.switch_to(b);
        }
        let obj = fx.obj.clone().unwrap();
        fx.emit(Stmt::Eval(rt("sim_inner", vec![obj, Value::Int(level as i64)])));
    }

    fn lower_ctor(&mut self, i: ClassId, c: &hir::Class) {
        let id = self.m.classes[i].ctor;
        let st = self.unit_struct[&c.scope];
        let mut fx = self.new_fx(id, c.scope);
        let parent_unit = self.hir.unit(c.parent);
        fx.f.env = Some(self.env_ty(parent_unit));
        fx.f.result = Ty::Ptr(st);
        let o = fx.local("_o", Ty::Ptr(st));
        fx.emit(Stmt::Assign(
            Place::Local(o),
            Value::Cast(Ty::Ptr(st), Box::new(rt("sim_new", vec![Value::ClassDesc(i)]))),
        ));
        let as_obj = Value::Cast(Ty::Object, Box::new(Value::use_local(o)));
        // The header's link serves every level of the prefix chain, all
        // declared in one block; a prefixed block has its own besides.
        let prefix_unit = self.hir.unit(self.hir.classes[self.hir.chain(i)[0]].parent);
        let link = self.walk(Value::Use(Place::Env), parent_unit, prefix_unit);
        fx.emit(Stmt::Assign(
            Place::ObjOuter { base: Box::new(as_obj.clone()), outer: self.unit_struct.get(&prefix_unit).copied() },
            link,
        ));
        if c.block {
            fx.emit(Stmt::Assign(Place::Field { base: Box::new(Value::use_local(o)), st, field: 1 }, Value::Use(Place::Env)));
        }
        let mut pi = 0;
        for k in self.hir.chain(i) {
            let kc = &self.hir.classes[k];
            let kst = self.unit_struct[&kc.scope];
            for &p in &kc.params {
                let var = &self.hir.vars[p];
                // Levels of the chain may declare parameters of the same name.
                let name = if fx.f.params.iter().any(|(n, _)| *n == var.c_name) {
                    format!("{}_{}", var.c_name, pi)
                } else {
                    var.c_name.clone()
                };
                fx.f.params.push((name, self.sir_ty(var.ty)));
                fx.emit(Stmt::Assign(
                    Place::Field { base: Box::new(Value::use_local(o)), st: kst, field: self.var_field[&p] },
                    Value::Use(Place::Param(pi)),
                ));
                pi += 1;
            }
        }
        let sys = if self.m.classes[i].may_detach { self.system(Value::Use(Place::Env), i) } else { Value::Null };
        fx.emit(Stmt::Eval(rt("sim_run_bodies", vec![as_obj, sys])));
        self.finish(id, fx, Some(Value::use_local(o)));
    }

    fn may_detach(&self, i: ClassId) -> bool {
        !self.hir.classes[i].block && self.hir.chain(i).iter().any(|k| self.detaching.contains(k))
    }

    /// The system head objects of class `i` are local to: the block
    /// directly containing the declaration.  The program's block and the
    /// block of the system classes around it share the program's system,
    /// since no class declared in the latter detaches.
    fn head(&self, i: ClassId) -> Head {
        let u = self.hir.unit(self.hir.classes[i].parent);
        match self.hir.scopes[u].kind {
            ScopeKind::Main | ScopeKind::Module(_) => Head::Program,
            ScopeKind::Block if u == self.hir.program => Head::Program,
            ScopeKind::Block if self.hir.procs.iter().any(|p| p.body_scope == Some(u)) => Head::None,
            ScopeKind::Block => Head::Frame(u),
            ScopeKind::Class(k) if self.hir.classes.iter().enumerate().any(|(b, c)| c.block && self.hir.is_subclass(b, k)) => {
                Head::Block
            }
            _ => Head::None,
        }
    }

    /// The system of an object of class `i`, null for none, from `env`, a
    /// pointer to the frame or object the class is declared in.
    fn system(&self, env: Value, i: ClassId) -> Value {
        match self.head(i) {
            Head::Program => rt("sim_system", vec![Value::Null]),
            Head::Frame(u) => {
                let field = Place::Field { base: Box::new(env), st: self.unit_struct[&u], field: self.system_field[&u] };
                rt("sim_system", vec![Value::AddrOf(field)])
            }
            Head::Block => rt("sim_block_system", vec![env]),
            Head::None => Value::Null,
        }
    }

    // ---- Static links ------------------------------------------------

    fn outer_of(&self, p: Value, u: ScopeId) -> Value {
        match self.hir.scopes[u].kind {
            ScopeKind::Class(c) if self.hir.classes[c].block => {
                Value::Use(Place::Field { base: Box::new(p), st: self.unit_struct[&u], field: 1 })
            }
            ScopeKind::Class(_) => {
                let outer = self.hir.parent_unit(u).and_then(|pu| self.unit_struct.get(&pu).copied());
                Value::Use(Place::ObjOuter { base: Box::new(Value::Cast(Ty::Object, Box::new(p))), outer })
            }
            _ => Value::Use(Place::Field { base: Box::new(p), st: self.unit_struct[&u], field: 0 }),
        }
    }

    /// Whether unit `u` is unit `target`, or an object of a class that has
    /// `target`'s class as prefix (its object serves as both).
    fn unit_matches(&self, u: ScopeId, target: ScopeId) -> bool {
        if u == target {
            return true;
        }
        match (self.hir.scopes[u].kind, self.hir.scopes[target].kind) {
            (ScopeKind::Class(a), ScopeKind::Class(b)) => self.hir.is_subclass(a, b),
            _ => false,
        }
    }

    /// Follows static links from `p`, a pointer to unit `from`'s frame,
    /// out to unit `to`.
    fn walk(&self, mut p: Value, mut from: ScopeId, to: ScopeId) -> Value {
        if self.is_module_unit(to) {
            return Value::Null;
        }
        while !self.unit_matches(from, to) {
            p = self.outer_of(p, from);
            from = self.hir.parent_unit(from).expect("static link walk past the main block");
        }
        p
    }

    /// A pointer to unit `target`'s frame or object, from the current unit.
    fn unit_ptr(&self, fx: &Fx, target: ScopeId) -> Value {
        if self.is_module_unit(target) {
            return Value::Null;
        }
        if self.unit_matches(fx.unit, target) {
            return fx.own.clone().expect("unit without frame");
        }
        let from = self.hir.parent_unit(fx.unit).expect("no enclosing unit");
        self.walk(fx.parent.clone().expect("no static link"), from, target)
    }

    fn cast_ptr(&self, v: Value, st: StructId) -> Value {
        Value::Cast(Ty::Ptr(st), Box::new(v))
    }

    /// The place of a variable of the current unit.
    fn unit_var_place(&self, fx: &Fx, v: VarId) -> Place {
        if let Some(p) = fx.var_place.get(&v) {
            return p.clone();
        }
        let st = self.unit_struct[&self.hir.vars[v].unit];
        Place::Field { base: Box::new(fx.own.clone().unwrap()), st, field: self.var_field[&v] }
    }

    fn var_place(&self, fx: &mut Fx, v: VarId, via: ScopeId) -> Place {
        if let Some(p) = fx.var_place.get(&v) {
            return p.clone();
        }
        let vu = self.hir.vars[v].unit;
        if via == fx.unit && vu == fx.unit {
            return self.unit_var_place(fx, v);
        }
        let base = self.unit_ptr(fx, via);
        Place::Field { base: Box::new(base), st: self.unit_struct[&vu], field: self.var_field[&v] }
    }

    // ---- Statements --------------------------------------------------

    /// The line of a span in the program's source, or 0 for the system
    /// classes and the environment, whose code keeps the line of the
    /// statement using it.
    fn src_line(&self, span: simc_syntax::Span) -> u32 {
        if self.m.name != simc_sema::ENVIRONMENT && self.file.contains(span.lo) {
            self.file.line(span.lo)
        } else {
            0
        }
    }

    fn line(&self, fx: &mut Fx, span: simc_syntax::Span) {
        let line = self.src_line(span);
        if line != 0 {
            fx.emit(Stmt::Line(line));
        }
    }

    fn stmts(&mut self, fx: &mut Fx, ss: &[hir::Stmt]) {
        for s in ss {
            self.stmt(fx, s);
        }
    }

    fn stmt(&mut self, fx: &mut Fx, s: &hir::Stmt) {
        use hir::StmtKind as S;
        match &s.kind {
            S::If { .. } | S::While { .. } | S::For { .. } => {}
            _ => self.line(fx, s.span),
        }
        match &s.kind {
            S::Assign { targets, op, value } => self.assign(fx, targets, *op, value),
            S::Expr(e) => {
                let v = self.expr(fx, e);
                fx.emit(Stmt::Eval(v));
            }
            S::If { cond, then, els } => {
                self.line(fx, s.span);
                let c = self.expr(fx, cond);
                let bt = fx.new_block();
                let be = if els.is_empty() { None } else { Some(fx.new_block()) };
                let join = fx.new_block();
                fx.terminate(Term::Branch(c, bt, be.unwrap_or(join)));
                fx.switch_to(bt);
                self.stmts(fx, then);
                fx.terminate(Term::Jump(join));
                if let Some(be) = be {
                    fx.switch_to(be);
                    self.stmts(fx, els);
                    fx.terminate(Term::Jump(join));
                }
                fx.switch_to(join);
            }
            S::While { cond, body } => {
                let head = fx.new_block();
                let bb = fx.new_block();
                let exit = fx.new_block();
                fx.terminate(Term::Jump(head));
                fx.switch_to(head);
                self.line(fx, s.span);
                let c = self.expr(fx, cond);
                fx.terminate(Term::Branch(c, bb, exit));
                fx.switch_to(bb);
                self.stmts(fx, body);
                fx.terminate(Term::Jump(head));
                fx.switch_to(exit);
            }
            S::For { var, op, elems, body } => self.for_stmt(fx, s, var, *op, elems, body),
            S::Block { scope, body } => self.block(fx, *scope, body),
            S::Inner => {
                let FuncKind::ClassBody { level, .. } = fx.f.kind else { unreachable!() };
                self.inner_point(fx, level);
            }
            S::Label(l) => {
                let b = fx.label_block(*l);
                fx.terminate(Term::Jump(b));
                fx.switch_to(b);
            }
            S::Goto(target) => self.goto(fx, target),
        }
    }

    /// A jump to a label of the current function is a plain jump, after
    /// popping the unwind records of the units it leaves; any other jump
    /// unwinds to the label's activation.
    fn goto(&mut self, fx: &mut Fx, target: &hir::Expr) {
        if let hir::ExprKind::Label { label, .. } = target.kind {
            let lu = self.hir.unit(self.hir.labels[label].scope);
            if let Some(pos) = fx.units.iter().position(|&(u, _)| u == lu) {
                if let Some(&(_, Some(buf))) = fx.units[pos + 1..].iter().find(|(_, b)| b.is_some()) {
                    fx.emit(Stmt::Eval(rt("sim_unwind_pop", vec![Value::AddrOf(Place::Local(buf))])));
                }
                let b = fx.label_block(label);
                fx.terminate(Term::Jump(b));
                return;
            }
        }
        let v = self.expr(fx, target);
        fx.emit(Stmt::Eval(rt("sim_goto", vec![v])));
        fx.terminate(Term::Unreachable);
    }

    /// A block with declarations.  A block unit gets a new frame, linked to
    /// the enclosing one, and becomes the current unit; either way the
    /// block's variables are initialised.
    fn block(&mut self, fx: &mut Fx, scope: ScopeId, body: &[hir::Stmt]) {
        let saved = (fx.unit, fx.own.clone(), fx.parent.clone());
        if self.hir.unit(scope) == scope {
            if let Some(&mode) = self.frame_mode.get(&scope) {
                let n = fx.f.locals.len();
                let (FrameMode::Stack(st) | FrameMode::Heap(st)) = mode else { unreachable!() };
                let p = fx.local(format!("_blk{}", n), Ty::Ptr(st));
                let alloc = if let FrameMode::Heap(_) = mode {
                    Value::NewFrame(st)
                } else {
                    let s = fx.local(format!("_blk{}_s", n), Ty::Frame(st));
                    Value::AddrOf(Place::Local(s))
                };
                fx.emit(Stmt::Assign(Place::Local(p), alloc));
                let link = fx.own.clone().expect("block unit inside a unit without frame");
                fx.emit(Stmt::Assign(Place::Field { base: Box::new(Value::use_local(p)), st, field: 0 }, link));
                fx.parent = fx.own.take();
                fx.own = Some(Value::use_local(p));
            }
            fx.unit = scope;
            fx.units.push((scope, None));
            for (v, var) in self.hir.vars.iter().enumerate() {
                if var.unit == scope && !self.captured.contains(&v) {
                    let l = fx.local(var.c_name.clone(), self.sir_ty(var.ty));
                    fx.var_place.insert(v, Place::Local(l));
                }
            }
        }
        for (v, var) in self.hir.vars.iter().enumerate() {
            if var.scope == scope && var.ty != hir::Ty::Void {
                let place = self.var_place(fx, v, var.unit);
                fx.emit(Stmt::Assign(place, self.zero(var.ty)));
            }
        }
        self.make_arrays(fx, scope);
        let own_unit = self.hir.unit(scope) == scope;
        if own_unit {
            self.unwind_point(fx);
        }
        self.stmts(fx, body);
        if own_unit {
            self.leave_unit(fx);
            fx.units.pop();
        }
        (fx.unit, fx.own, fx.parent) = saved;
    }

    /// Creates the arrays declared in `scope`, in declaration order.
    fn make_arrays(&mut self, fx: &mut Fx, scope: ScopeId) {
        for a in &self.hir.arrays {
            let var = &self.hir.vars[a.var];
            if var.scope != scope {
                continue;
            }
            let hir::Ty::Array(elem) = var.ty else { unreachable!() };
            let ety = self.sir_ty(elem.ty());
            let kind = match elem {
                hir::Elem::Text => 2,
                hir::Elem::Ref(_) => 1,
                _ => 0,
            };
            let refs: Vec<&hir::Expr> = a.bounds.iter().flat_map(|(lo, hi)| [lo, hi]).collect();
            let bounds = self.operands(fx, &refs);
            let place = self.var_place(fx, a.var, var.unit);
            let v = rt(
                "sim_array_new",
                vec![Value::SizeOf(ety), Value::Int(kind), Value::Int(a.bounds.len() as i64), Value::IntList(bounds)],
            );
            fx.emit(Stmt::Assign(place, v));
        }
    }

    fn place(&mut self, fx: &mut Fx, e: &hir::Expr) -> Place {
        match &e.kind {
            hir::ExprKind::Var { var, via } => self.var_place(fx, *var, *via),
            hir::ExprKind::Field { obj, var } => {
                let o = self.expr(fx, obj);
                let st = self.unit_struct[&self.hir.vars[*var].unit];
                Place::Field { base: Box::new(rt("sim_chk", vec![o])), st, field: self.var_field[var] }
            }
            hir::ExprKind::Index { array, index } => {
                let mut refs: Vec<&hir::Expr> = vec![array];
                refs.extend(index.iter());
                let mut vals = self.operands(fx, &refs);
                let arr = vals.remove(0);
                Place::Elem { arr: Box::new(arr), index: vals, ty: self.sir_ty(e.ty) }
            }
            _ => unreachable!("not an lvalue"),
        }
    }

    /// Stores `v` (of HIR type `from`) into `target`.
    fn store(&mut self, fx: &mut Fx, target: &hir::Expr, op: AssignOp, v: Value, from: hir::Ty) {
        self.store_dest(fx, target, &Dest::Late, op, v, from);
    }

    /// Stores `v` (of HIR type `from`) into `target`, evaluated beforehand
    /// as `dest`.
    fn store_dest(&mut self, fx: &mut Fx, target: &hir::Expr, dest: &Dest, op: AssignOp, v: Value, from: hir::Ty) {
        if let hir::ExprKind::NameParam { var, via } = target.kind {
            let name = Value::Use(self.var_place(fx, var, via));
            let v = self.convert(v, from, target.ty);
            let code = if op == AssignOp::Value && target.ty == hir::Ty::Text { 2 } else { 1 };
            let loc = match dest {
                Dest::Name(loc) => loc.clone(),
                _ => Value::Null,
            };
            let ty = self.sir_ty(target.ty);
            let call = Value::CallName { name: Box::new(name), ty, op: code, arg: Box::new(v), loc: Box::new(loc) };
            fx.emit(Stmt::Eval(call));
            return;
        }
        let p = match dest {
            Dest::Addr(a) => Place::Deref { ptr: Box::new(a.clone()), ty: self.sir_ty(target.ty) },
            Dest::Text(t) => {
                fx.emit(Stmt::Eval(rt("sim_textassign", vec![Value::use_local(*t), v])));
                return;
            }
            _ if !matches!(target.kind, hir::ExprKind::Var { .. } | hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. }) => {
                // A text value assignment to a text expression.
                let t = self.expr(fx, target);
                fx.emit(Stmt::Eval(rt("sim_textassign", vec![t, v])));
                return;
            }
            _ => self.place(fx, target),
        };
        let v = self.convert(v, from, target.ty);
        if op == AssignOp::Value && target.ty == hir::Ty::Text {
            fx.emit(Stmt::Eval(rt("sim_textassign", vec![Value::Use(p), v])));
        } else {
            fx.emit(Stmt::Assign(p, v));
        }
    }

    /// Evaluates the left part `target` ahead of the right part, if what is
    /// evaluated in between has effects that could change it.
    fn locate(&mut self, fx: &mut Fx, target: &hir::Expr, effects_between: bool) -> Dest {
        if !effects_between {
            return Dest::Late;
        }
        match target.kind {
            hir::ExprKind::Var { .. } => Dest::Late,
            hir::ExprKind::NameParam { var, via } => {
                let slot = fx.temp(Ty::Opaque);
                fx.emit(Stmt::Assign(Place::Local(slot), Value::Null));
                let loc = Value::AddrOf(Place::Local(slot));
                let name = Value::Use(self.var_place(fx, var, via));
                let ty = self.sir_ty(target.ty);
                let zero = self.zero(target.ty);
                let call = Value::CallName { name: Box::new(name), ty, op: 3, arg: Box::new(zero), loc: Box::new(loc.clone()) };
                fx.emit(Stmt::Eval(call));
                Dest::Name(loc)
            }
            hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. } => {
                let p = self.place(fx, target);
                let slot = fx.temp(Ty::Opaque);
                fx.emit(Stmt::Assign(Place::Local(slot), Value::Cast(Ty::Opaque, Box::new(Value::AddrOf(p)))));
                Dest::Addr(Value::use_local(slot))
            }
            _ => {
                let t = self.expr(fx, target);
                let tmp = fx.temp(Ty::Text);
                fx.emit(Stmt::Assign(Place::Local(tmp), t));
                Dest::Text(tmp)
            }
        }
    }

    fn assign(&mut self, fx: &mut Fx, targets: &[hir::Expr], op: AssignOp, value: &hir::Expr) {
        let mut dests = Vec::new();
        for (i, t) in targets.iter().enumerate() {
            let effects_between = value.has_effects() || targets[i + 1..].iter().any(|x| x.has_effects());
            dests.push(self.locate(fx, t, effects_between));
        }
        let mut v = self.expr(fx, value);
        let mut from = value.ty;
        if targets.len() == 1 {
            self.store_dest(fx, &targets[0], &dests[0], op, v, from);
            return;
        }
        for (t, d) in targets.iter().zip(&dests).rev() {
            let ty = self.sir_ty(t.ty);
            let cv = self.convert(v, from, t.ty);
            let tmp = fx.temp(ty);
            fx.emit(Stmt::Assign(Place::Local(tmp), cv));
            self.store_dest(fx, t, d, op, Value::use_local(tmp), t.ty);
            v = Value::use_local(tmp);
            from = t.ty;
        }
    }

    fn for_stmt(
        &mut self,
        fx: &mut Fx,
        s: &hir::Stmt,
        var: &hir::Expr,
        op: AssignOp,
        elems: &[hir::ForElem],
        body: &[hir::Stmt],
    ) {
        // Each element sets the variable and jumps to the shared body; after
        // the body, control returns to that element's continuation.  With
        // several elements a selector local remembers which one is active.
        let body_b = fx.new_block();
        let exit = fx.new_block();
        let sel = if elems.len() > 1 { Some(fx.temp(Ty::Int)) } else { None };
        let mut conts = Vec::new();
        let mut next_elem = fx.new_block();
        fx.terminate(Term::Jump(next_elem));
        for (i, el) in elems.iter().enumerate() {
            fx.switch_to(next_elem);
            self.line(fx, s.span);
            next_elem = if i + 1 < elems.len() { fx.new_block() } else { exit };
            let cont = fx.new_block();
            let set_sel = |fx: &mut Fx| {
                if let Some(t) = sel {
                    fx.emit(Stmt::Assign(Place::Local(t), Value::Int(i as i64)));
                }
            };
            match el {
                hir::ForElem::Expr(e) => {
                    let v = self.expr(fx, e);
                    self.store(fx, var, op, v, e.ty);
                    set_sel(fx);
                    fx.terminate(Term::Jump(body_b));
                    fx.switch_to(cont);
                    fx.terminate(Term::Jump(next_elem));
                }
                hir::ForElem::While { value, cond } => {
                    let test = fx.new_block();
                    fx.terminate(Term::Jump(test));
                    fx.switch_to(test);
                    let v = self.expr(fx, value);
                    self.store(fx, var, op, v, value.ty);
                    let c = self.expr(fx, cond);
                    let go = fx.new_block();
                    fx.terminate(Term::Branch(c, go, next_elem));
                    fx.switch_to(go);
                    set_sel(fx);
                    fx.terminate(Term::Jump(body_b));
                    fx.switch_to(cont);
                    fx.terminate(Term::Jump(test));
                }
                hir::ForElem::StepUntil { init, step, until } => {
                    let v = self.expr(fx, init);
                    self.store(fx, var, op, v, init.ty);
                    let test = fx.new_block();
                    fx.terminate(Term::Jump(test));
                    fx.switch_to(test);
                    let ty = self.sir_ty(var.ty);
                    let cur = self.expr(fx, var);
                    let u = self.expr(fx, until);
                    // With a constant step the test is a plain comparison;
                    // otherwise (v - until) * sign(step) <= 0, the step
                    // evaluated afresh each time as the standard requires.
                    let c = match step_sign(step) {
                        Some(sign) => {
                            let op = if sign > 0 { BinOp::Le } else { BinOp::Ge };
                            Value::Binop(op, Box::new(cur), Box::new(u))
                        }
                        None => {
                            let u = if step.has_effects() { fx.spill(u, ty) } else { u };
                            let st = self.expr(fx, step);
                            let test = if ty == Ty::Int { "sim_fortest_i" } else { "sim_fortest_r" };
                            rt(test, vec![cur, u, st])
                        }
                    };
                    let go = fx.new_block();
                    fx.terminate(Term::Branch(c, go, next_elem));
                    fx.switch_to(go);
                    set_sel(fx);
                    fx.terminate(Term::Jump(body_b));
                    fx.switch_to(cont);
                    self.line(fx, s.span);
                    let cur = self.expr(fx, var);
                    let stv = self.expr(fx, step);
                    let sum = Value::Binop(BinOp::Add, Box::new(cur), Box::new(stv));
                    self.store(fx, var, AssignOp::Value, sum, var.ty);
                    fx.terminate(Term::Jump(test));
                }
            }
            conts.push(cont);
        }
        fx.switch_to(body_b);
        self.stmts(fx, body);
        match sel {
            Some(t) => fx.terminate(Term::Switch(Value::use_local(t), conts)),
            None => fx.terminate(Term::Jump(conts[0])),
        }
        fx.switch_to(exit);
    }

    // ---- Expressions -------------------------------------------------

    /// Converts between HIR types: integer and real, and pointer casts
    /// between classes of a prefix chain.
    fn convert(&self, v: Value, from: hir::Ty, to: hir::Ty) -> Value {
        match (from, to) {
            (a, b) if a == b => v,
            (hir::Ty::Int, hir::Ty::Real) => Value::Cast(Ty::Real, Box::new(v)),
            (hir::Ty::Real, hir::Ty::Int) => rt("sim_round", vec![v]),
            (hir::Ty::Ref(_), hir::Ty::Ref(_)) => {
                if matches!(v, Value::Null) {
                    return v;
                }
                // Narrowing happens only where a name parameter assigns
                // to its actual; elsewhere the checker inserts `qua`.
                let v = match (from, to) {
                    (hir::Ty::Ref(Some(a)), hir::Ty::Ref(Some(b))) if !self.hir.is_subclass(a, b) => {
                        rt("sim_qua", vec![v, Value::ClassDesc(b)])
                    }
                    _ => v,
                };
                Value::Cast(self.sir_ty(to), Box::new(v))
            }
            _ => v,
        }
    }

    /// Lowers operands left to right, spilling each to a temporary when a
    /// later one could change what it reads.
    fn operands(&mut self, fx: &mut Fx, es: &[&hir::Expr]) -> Vec<Value> {
        let mut out = Vec::new();
        for (i, e) in es.iter().enumerate() {
            let v = self.expr(fx, e);
            let later_effects = es[i + 1..].iter().any(|x| x.has_effects());
            out.push(if later_effects { fx.spill(v, self.sir_ty(e.ty)) } else { v });
        }
        out
    }

    fn expr(&mut self, fx: &mut Fx, e: &hir::Expr) -> Value {
        use hir::ExprKind as E;
        match &e.kind {
            E::Int(v) => Value::Int(*v),
            E::Real(v) => Value::Real(*v),
            E::Bool(v) => Value::Bool(*v),
            E::Char(v) => Value::Char(*v),
            E::Text(t) => Value::Text(self.text_const(t, e.span)),
            E::None => Value::Null,
            E::Notext => Value::Notext,
            E::Var { .. } | E::Field { .. } | E::Index { .. } => Value::Use(self.place(fx, e)),
            E::Call { proc, args, .. } if self.hir.procs[*proc].external.is_some() => self.call_c(fx, *proc, args),
            E::Call { proc, obj, via, args } => {
                let p = &self.hir.procs[*proc];
                let parent_unit = self.hir.unit(p.parent);
                let env = match obj {
                    Some(o) => {
                        let ov = self.expr(fx, o);
                        let ov = if args.iter().any(|a| a.has_effects()) { fx.spill(ov, self.sir_ty(o.ty)) } else { ov };
                        self.cast_ptr(rt("sim_chk", vec![ov]), self.unit_struct[&parent_unit])
                    }
                    None => self.env_for(fx, *via, parent_unit),
                };
                let params = p.params.clone();
                let args = self.args(fx, &params, args);
                Value::Call { f: self.proc_func[*proc], env: Some(Box::new(env)), args }
            }
            E::VirtualCall { virt, obj, via, args } => {
                let v = &self.hir.virtuals[*virt];
                let o = match obj {
                    Some(o) => self.expr(fx, o),
                    None => self.unit_ptr(fx, *via),
                };
                let o = fx.spill(Value::Cast(Ty::Object, Box::new(o)), Ty::Object);
                let params: Vec<Ty> = v.params.iter().map(|&p| self.var_ty(p)).collect();
                let result = self.sir_ty(v.result);
                let slot = v.slot;
                let vparams = v.params.clone();
                let args = self.args(fx, &vparams, args);
                Value::CallVirtual { obj: Box::new(o), slot, params, result, args }
            }
            E::New { class, via, args } => {
                let c = &self.hir.classes[*class];
                let parent_unit = self.hir.unit(c.parent);
                let env = self.env_for(fx, *via, parent_unit);
                let params: Vec<VarId> =
                    self.hir.chain(*class).iter().flat_map(|&k| self.hir.classes[k].params.clone()).collect();
                let args = self.args(fx, &params, args);
                Value::Call { f: self.m.classes[*class].ctor, env: Some(Box::new(env)), args }
            }
            E::This { class, via } => {
                let v = self.unit_ptr(fx, *via);
                let st = self.unit_struct[&self.hir.classes[*class].scope];
                match self.hir.scopes[*via].kind {
                    ScopeKind::Class(k) if k == *class => v,
                    _ => self.cast_ptr(v, st),
                }
            }
            E::Qua { obj, class } => {
                let o = self.expr(fx, obj);
                let st = self.unit_struct[&self.hir.classes[*class].scope];
                self.cast_ptr(rt("sim_qua", vec![o, Value::ClassDesc(*class)]), st)
            }
            E::Is { obj, class } => {
                let o = self.expr(fx, obj);
                rt("sim_is", vec![o, Value::ClassDesc(*class)])
            }
            E::In { obj, class } => {
                let o = self.expr(fx, obj);
                rt("sim_in", vec![o, Value::ClassDesc(*class)])
            }
            E::Convert(x) => {
                let v = self.expr(fx, x);
                self.convert(v, x.ty, e.ty)
            }
            E::Unary { op, expr } => {
                let v = self.expr(fx, expr);
                let op = match op {
                    ast::UnOp::Neg => UnOp::Neg,
                    ast::UnOp::Not => UnOp::Not,
                    ast::UnOp::Plus => return v,
                };
                Value::Unop(op, Box::new(v))
            }
            E::Binary { op, lhs, rhs } => self.binary(fx, *op, lhs, rhs),
            E::Cond { cond, then, els } => {
                let c = self.expr(fx, cond);
                // A branch of a subclass is widened to the common type.
                if !then.has_effects() && !els.has_effects() {
                    let t = self.expr(fx, then);
                    let t = self.convert(t, then.ty, e.ty);
                    let f = self.expr(fx, els);
                    let f = self.convert(f, els.ty, e.ty);
                    return Value::Cond(Box::new(c), Box::new(t), Box::new(f));
                }
                let ty = self.sir_ty(e.ty);
                let tmp = fx.temp(ty);
                let (bt, bf, join) = (fx.new_block(), fx.new_block(), fx.new_block());
                fx.terminate(Term::Branch(c, bt, bf));
                fx.switch_to(bt);
                let t = self.expr(fx, then);
                let t = self.convert(t, then.ty, e.ty);
                fx.emit(Stmt::Assign(Place::Local(tmp), t));
                fx.terminate(Term::Jump(join));
                fx.switch_to(bf);
                let f = self.expr(fx, els);
                let f = self.convert(f, els.ty, e.ty);
                fx.emit(Stmt::Assign(Place::Local(tmp), f));
                fx.terminate(Term::Jump(join));
                fx.switch_to(join);
                Value::use_local(tmp)
            }
            E::Builtin { f, args } => match f {
                Builtin::SourceLine => Value::Int(self.src_line(e.span) as i64),
                Builtin::MaxRank => Value::Int(255),
                Builtin::MaxInt => Value::Int(i64::MAX),
                Builtin::MinInt => Value::Int(i64::MIN),
                Builtin::MaxReal | Builtin::MaxLongReal => Value::Real(f64::MAX),
                Builtin::MinReal | Builtin::MinLongReal => Value::Real(-f64::MAX),
                Builtin::SimulaId => {
                    let simid = self.text_const(concat!("simc-", env!("CARGO_PKG_VERSION")).as_bytes(), e.span);
                    rt("sim_simulaid", vec![Value::Text(simid)])
                }
                _ => self.builtin(fx, *f, args, e.ty),
            },
            E::NameParam { var, via } => {
                let name = Value::Use(self.var_place(fx, *var, *via));
                let ty = self.sir_ty(e.ty);
                let zero = self.zero(e.ty);
                Value::CallName { name: Box::new(name), ty, op: 0, arg: Box::new(zero), loc: Box::new(Value::Null) }
            }
            E::Thunk { get, target, via } => {
                let f = self.thunk(e, get, target.as_deref(), *via);
                let env = self.unit_ptr(fx, *via);
                Value::MakeName { f, env: Box::new(Value::Cast(Ty::Opaque, Box::new(env))) }
            }
            E::CallFormal { var, via, args } => {
                let closure = Value::Use(self.var_place(fx, *var, *via));
                let hir::Ty::Proc(sig) = self.hir.vars[*var].ty else { unreachable!() };
                let sig = &self.hir.sigs[sig];
                if sig.open {
                    let result = sig.result;
                    let a = self.open_args(fx, args);
                    return Value::CallClosure { closure: Box::new(closure), params: vec![Ty::Opaque], result: self.sir_ty(result), args: vec![a] };
                }
                let params = sig.params.iter().map(|&p| self.var_ty(p)).collect();
                let result = self.sir_ty(sig.result);
                let sparams = sig.params.clone();
                let args = self.args(fx, &sparams, args);
                Value::CallClosure { closure: Box::new(closure), params, result, args }
            }
            E::ProcValue { actual, adapt, obj } => {
                let hir::Ty::Proc(sig) = e.ty else { unreachable!() };
                self.proc_value(fx, *actual, *adapt, obj.as_deref(), sig)
            }
            E::Label { label, via } => {
                Value::Label { frame: Box::new(self.unit_ptr(fx, *via)), index: self.label_code(*label) }
            }
            E::SwitchElem { switch, via, index } => {
                let su = self.hir.unit(self.hir.switches[*switch].scope);
                let env = self.unit_ptr(fx, *via);
                let env = if *via == su { env } else { self.cast_ptr(env, self.unit_struct[&su]) };
                let i = self.expr(fx, index);
                Value::Call { f: self.switch_func[*switch], env: Some(Box::new(env)), args: vec![i] }
            }
        }
    }

    /// A thunk for the actual of a name parameter: `T f(void *env, sim_int
    /// op, T v)`, evaluating the actual in the unit `via` to get its value
    /// (op 0) or to assign `v` to it (op 1, or 2 for a text value).
    fn thunk(&mut self, e: &hir::Expr, get: &hir::Expr, target: Option<&hir::Expr>, via: ScopeId) -> FuncId {
        let name = format!("{}_thunk{}", self.m.name, self.m.functions.len());
        let id = self.placeholder(name, FuncKind::Proc, self.src_line(e.span));
        let mut fx = self.new_fx(id, via);
        let ty = self.sir_ty(e.ty);
        fx.f.env = Some(Ty::Opaque);
        fx.f.params = vec![("_op".into(), Ty::Int), ("_v".into(), ty), ("_loc".into(), Ty::Opaque)];
        fx.f.result = ty;
        let own = self.cast_ptr(Value::Use(Place::Env), self.unit_struct[&via]);
        fx.parent = self.hir.parent_unit(via).map(|_| self.outer_of(own.clone(), via));
        fx.own = Some(own);
        let op = Value::Use(Place::Param(0));
        let v = Value::Use(Place::Param(1));
        let loc = Value::Use(Place::Param(2));
        let op_is = |n: i64| Value::Binop(BinOp::Eq, Box::new(op.clone()), Box::new(Value::Int(n)));
        let (bget, bset) = (fx.new_block(), fx.new_block());
        fx.terminate(Term::Branch(op_is(0), bget, bset));
        fx.switch_to(bget);
        let g = self.expr(&mut fx, get);
        let g = self.convert(g, get.ty, e.ty);
        fx.terminate(Term::Return(Some(g)));
        fx.switch_to(bset);
        if let Some(t) = target {
            let (blocate, bstore) = (fx.new_block(), fx.new_block());
            fx.terminate(Term::Branch(op_is(3), blocate, bstore));
            fx.switch_to(blocate);
            self.thunk_locate(&mut fx, t, loc.clone());
            fx.terminate(Term::Return(Some(v.clone())));
            fx.switch_to(bstore);
        }
        match target {
            Some(t) if e.ty == hir::Ty::Text => {
                let (bval, bref) = (fx.new_block(), fx.new_block());
                fx.terminate(Term::Branch(op_is(2), bval, bref));
                fx.switch_to(bval);
                self.thunk_store(&mut fx, t, AssignOp::Value, v.clone(), e.ty, loc.clone());
                fx.terminate(Term::Return(Some(v.clone())));
                fx.switch_to(bref);
                self.thunk_store(&mut fx, t, AssignOp::Ref, v.clone(), e.ty, loc);
            }
            Some(t) => {
                let aop = if e.ty.is_ref() { AssignOp::Ref } else { AssignOp::Value };
                self.thunk_store(&mut fx, t, aop, v.clone(), e.ty, loc);
            }
            None => {
                fx.emit(Stmt::Eval(rt("sim_name_assign_error", vec![])));
                fx.terminate(Term::Unreachable);
            }
        }
        fx.terminate(Term::Return(Some(v)));
        self.m.functions[id] = fx.f;
        id
    }

    /// In a thunk, locates the actual parameter `t` in `*loc`: the address
    /// of a variable, or what the actual's own thunk locates.  A text
    /// expression is left to be evaluated when assigned to.
    fn thunk_locate(&mut self, fx: &mut Fx, t: &hir::Expr, loc: Value) {
        match t.kind {
            hir::ExprKind::NameParam { var, via } => {
                let name = Value::Use(self.var_place(fx, var, via));
                let ty = self.sir_ty(t.ty);
                let zero = self.zero(t.ty);
                fx.emit(Stmt::Eval(Value::CallName { name: Box::new(name), ty, op: 3, arg: Box::new(zero), loc: Box::new(loc) }));
            }
            hir::ExprKind::Var { .. } | hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. } => {
                let p = self.place(fx, t);
                let at = Place::Deref { ptr: Box::new(loc), ty: Ty::Opaque };
                fx.emit(Stmt::Assign(at, Value::Cast(Ty::Opaque, Box::new(Value::AddrOf(p)))));
            }
            _ => {}
        }
    }

    /// In a thunk, stores `v` into the actual parameter `t`: at the address
    /// in `*loc` if `loc` is not null, located there beforehand.
    fn thunk_store(&mut self, fx: &mut Fx, t: &hir::Expr, op: AssignOp, v: Value, from: hir::Ty, loc: Value) {
        match t.kind {
            hir::ExprKind::NameParam { .. } => self.store_dest(fx, t, &Dest::Name(loc), op, v, from),
            hir::ExprKind::Var { .. } | hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. } => {
                let (bat, blate, join) = (fx.new_block(), fx.new_block(), fx.new_block());
                fx.terminate(Term::Branch(Value::Binop(BinOp::Ne, Box::new(loc.clone()), Box::new(Value::Null)), bat, blate));
                fx.switch_to(bat);
                let at = Value::Use(Place::Deref { ptr: Box::new(loc), ty: Ty::Opaque });
                self.store_dest(fx, t, &Dest::Addr(at), op, v.clone(), from);
                fx.terminate(Term::Jump(join));
                fx.switch_to(blate);
                self.store_dest(fx, t, &Dest::Late, op, v, from);
                fx.terminate(Term::Jump(join));
                fx.switch_to(join);
            }
            _ => self.store_dest(fx, t, &Dest::Late, op, v, from),
        }
    }

    /// A call of an external C procedure, passing values as cim does: a
    /// text by value as a new NUL-terminated copy and by reference as the
    /// address of its first character, an array as the address of its
    /// first element (of a copy, by value), a simple value by reference as
    /// a pointer to it; a text result is copied from the C string.
    fn call_c(&mut self, fx: &mut Fx, proc: hir::ProcId, args: &[hir::Expr]) -> Value {
        let p = &self.hir.procs[proc];
        let base = |t: hir::Ty| match t {
            hir::Ty::Int | hir::Ty::Array(hir::Elem::Int) => CBase::Long,
            hir::Ty::Real | hir::Ty::Array(hir::Elem::Real) => CBase::Double,
            _ => CBase::Char,
        };
        let mut params = Vec::new();
        let mut vals = Vec::new();
        let mut writeback = Vec::new();
        // Procedures become callback closures instead.
        let refs: Vec<&hir::Expr> = args.iter().filter(|a| !matches!(a.ty, hir::Ty::Proc(_))).collect();
        let mut operands = self.operands(fx, &refs).into_iter();
        for (&v, a) in p.params.iter().zip(args) {
            let val = if matches!(a.ty, hir::Ty::Proc(_)) { Value::Null } else { operands.next().unwrap() };
            let var = &self.hir.vars[v];
            let by_ref = var.kind == VarKind::Param(hir::ParamMode::Ref);
            let (ct, x) = match var.ty {
                hir::Ty::Proc(sig) => {
                    let hir::ExprKind::ProcValue { actual, obj, .. } = &a.kind else { unreachable!() };
                    (CType::Closure, self.callback_closure(fx, *actual, obj.as_deref(), sig))
                }
                hir::Ty::Text if by_ref => (CType::Ptr(CBase::Char), rt("sim_text_chars", vec![val])),
                hir::Ty::Text => (CType::Ptr(CBase::Char), rt("sim_text_cstr", vec![val])),
                hir::Ty::Array(_) => {
                    let f = if by_ref { "sim_array_elems" } else { "sim_array_elems_copy" };
                    (CType::Ptr(base(var.ty)), rt(f, vec![val]))
                }
                t if by_ref => {
                    // The address of the variable, or of a temporary that is
                    // stored back where the actual cannot be addressed.
                    let place = match &a.kind {
                        hir::ExprKind::Var { .. } | hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. } => {
                            match val {
                                Value::Use(p) => p,
                                other => {
                                    let tmp = fx.temp(self.sir_ty(t));
                                    fx.emit(Stmt::Assign(Place::Local(tmp), other));
                                    Place::Local(tmp)
                                }
                            }
                        }
                        _ => {
                            let tmp = fx.temp(self.sir_ty(t));
                            fx.emit(Stmt::Assign(Place::Local(tmp), val));
                            if matches!(a.kind, hir::ExprKind::NameParam { .. }) {
                                writeback.push((a, Value::use_local(tmp)));
                            }
                            Place::Local(tmp)
                        }
                    };
                    (CType::Ptr(base(t)), Value::AddrOf(place))
                }
                t => {
                    let ct = match base(t) {
                        CBase::Long => CType::Long,
                        CBase::Double => CType::Double,
                        CBase::Char => CType::Char,
                    };
                    (ct, val)
                }
            };
            params.push(ct);
            vals.push(x);
        }
        let result = match p.result {
            hir::Ty::Void => CType::Void,
            hir::Ty::Int => CType::Long,
            hir::Ty::Real => CType::Double,
            hir::Ty::Text => CType::Ptr(CBase::Char),
            _ => CType::Char,
        };
        let cf = CFunction { name: p.external.clone().unwrap(), result, params };
        let f = match self.m.c_functions.iter().position(|c| *c == cf) {
            Some(i) => i,
            None => {
                self.m.c_functions.push(cf);
                self.m.c_functions.len() - 1
            }
        };
        let call = Value::CallC { f, args: vals };
        let ty = p.result;
        let v = match ty {
            hir::Ty::Void | hir::Ty::Int | hir::Ty::Real => call,
            hir::Ty::Text => rt("sim_cstr_text", vec![call]),
            hir::Ty::Bool => Value::Binop(BinOp::Ne, Box::new(call), Box::new(Value::Int(0))),
            _ => Value::Cast(Ty::Char, Box::new(call)),
        };
        if writeback.is_empty() {
            return v;
        }
        // The call first, then the values C left in the temporaries.
        let v = if ty == hir::Ty::Void {
            fx.emit(Stmt::Eval(v));
            Value::Int(0)
        } else {
            fx.spill(v, self.sir_ty(ty))
        };
        for (a, t) in writeback {
            self.store(fx, a, AssignOp::Value, t, a.ty);
        }
        v
    }

    /// A procedure as a closure.  With `adapt`, a typed procedure stands
    /// for an untyped formal of signature `sig`, and an adapter function
    /// calls it and drops the result.  Where either is specified by its
    /// type alone, an adapter passes the parameters between the two forms.
    fn proc_value(
        &mut self,
        fx: &mut Fx,
        actual: hir::ProcActual,
        adapt: bool,
        obj: Option<&hir::Expr>,
        sig: hir::SigId,
    ) -> Value {
        let open = self.hir.sigs[sig].open;
        let actual_open = self.formal_open(actual);
        if open || actual_open.is_some() {
            let env = match actual {
                hir::ProcActual::Formal { var, via } => {
                    let c = Value::Use(self.var_place(fx, var, via));
                    if open && actual_open.is_some() && !adapt {
                        return c;
                    }
                    rt("sim_closure_box", vec![c])
                }
                _ => self.actual_env(fx, actual, obj),
            };
            let f = match actual_open {
                Some(result) if !open => self.reopen(sig, result),
                _ => self.open_adapter(actual, self.hir.sigs[sig].result),
            };
            return Value::MakeClosure { f, env: Box::new(env) };
        }
        match actual {
            hir::ProcActual::Decl { proc, .. } => {
                let env = self.actual_env(fx, actual, obj);
                let f = if adapt { self.adapter(actual, sig) } else { self.proc_func[proc] };
                Value::MakeClosure { f, env: Box::new(env) }
            }
            hir::ProcActual::Virtual { virt, .. } => {
                let o = self.actual_env(fx, actual, obj);
                if adapt {
                    Value::MakeClosure { f: self.adapter(actual, sig), env: Box::new(o) }
                } else {
                    Value::VirtualClosure { obj: Box::new(o), slot: self.hir.virtuals[virt].slot }
                }
            }
            hir::ProcActual::Switch { switch, via } => {
                let su = self.hir.unit(self.hir.switches[switch].scope);
                let env = self.unit_ptr(fx, via);
                let env = if via == su { env } else { self.cast_ptr(env, self.unit_struct[&su]) };
                Value::MakeClosure { f: self.switch_func[switch], env: Box::new(env) }
            }
            hir::ProcActual::Formal { var, via } => {
                let c = Value::Use(self.var_place(fx, var, via));
                if adapt {
                    let boxed = rt("sim_closure_box", vec![c]);
                    Value::MakeClosure { f: self.adapter(actual, sig), env: Box::new(boxed) }
                } else {
                    c
                }
            }
        }
    }

    /// The environment of a declared or virtual procedure as a closure:
    /// its enclosing frame or object, or the object it is reached through.
    /// A virtual procedure's object is stable, for binding the slot.
    fn actual_env(&mut self, fx: &mut Fx, actual: hir::ProcActual, obj: Option<&hir::Expr>) -> Value {
        match actual {
            hir::ProcActual::Decl { proc, via } => {
                let parent_unit = self.hir.unit(self.hir.procs[proc].parent);
                match obj {
                    Some(o) => {
                        let v = self.expr(fx, o);
                        self.cast_ptr(rt("sim_chk", vec![v]), self.unit_struct[&parent_unit])
                    }
                    None => self.env_for(fx, via, parent_unit),
                }
            }
            hir::ProcActual::Virtual { via, .. } => {
                let o = match obj {
                    Some(o) => self.expr(fx, o),
                    None => self.unit_ptr(fx, via),
                };
                fx.spill(Value::Cast(Ty::Object, Box::new(o)), Ty::Object)
            }
            _ => unreachable!("only declared and virtual procedures have an environment of their own"),
        }
    }

    /// `void f(void *env, ...)` calling the typed procedure `actual` with
    /// the parameters of the untyped signature `sig` and dropping its
    /// result.  For a formal procedure passed on, env holds its closure.
    fn adapter(&mut self, actual: hir::ProcActual, sig: hir::SigId) -> FuncId {
        let name = format!("{}_adapter{}", self.m.name, self.m.functions.len());
        let id = self.placeholder(name, FuncKind::Proc, 0);
        let mut fx = self.new_fx(id, self.hir.main);
        let params = self.hir.sigs[sig].params.clone();
        fx.f.env = Some(Ty::Opaque);
        for (i, &p) in params.iter().enumerate() {
            fx.f.params.push((format!("_p{}", i), self.var_ty(p)));
        }
        let args: Vec<Value> = (0..params.len()).map(|i| Value::Use(Place::Param(i))).collect();
        let call = self.call_actual(&mut fx, actual, args, &params);
        fx.emit(Stmt::Eval(call));
        fx.terminate(Term::Return(None));
        self.m.functions[id] = fx.f;
        id
    }

    /// The result type of a formal procedure passed as `actual`, if it is
    /// specified by its type alone.
    fn formal_open(&self, actual: hir::ProcActual) -> Option<hir::Ty> {
        let hir::ProcActual::Formal { var, .. } = actual else { return None };
        let hir::Ty::Proc(s) = self.hir.vars[var].ty else { unreachable!() };
        let s = &self.hir.sigs[s];
        s.open.then_some(s.result)
    }

    /// `R f(void *env, void *args)`, R the SIR type of `result`: the
    /// closure of a procedure for a formal specified by its type alone.  It
    /// checks and converts the actual parameters described in args for the
    /// procedure's formal parameters and calls it, dropping its result for
    /// an untyped formal.  For a formal procedure passed on, env holds its
    /// closure.
    fn open_adapter(&mut self, actual: hir::ProcActual, result: hir::Ty) -> FuncId {
        let name = format!("{}_open{}", self.m.name, self.m.functions.len());
        let id = self.placeholder(name, FuncKind::Proc, 0);
        let mut fx = self.new_fx(id, self.hir.main);
        fx.f.env = Some(Ty::Opaque);
        fx.f.params = vec![("_args".into(), Ty::Opaque)];
        fx.f.result = self.sir_ty(result);
        let a = Value::Use(Place::Param(0));
        let (params, own) = match actual {
            hir::ProcActual::Decl { proc, .. } => (self.hir.procs[proc].params.clone(), self.hir.procs[proc].result),
            hir::ProcActual::Virtual { virt, .. } => (self.hir.virtuals[virt].params.clone(), self.hir.virtuals[virt].result),
            hir::ProcActual::Formal { var, .. } => {
                let hir::Ty::Proc(s) = self.hir.vars[var].ty else { unreachable!() };
                (self.hir.sigs[s].params.clone(), self.hir.sigs[s].result)
            }
            hir::ProcActual::Switch { .. } => unreachable!("a switch is never passed for a procedure"),
        };
        let call = match self.formal_open(actual) {
            Some(r) => self.call_open(&mut fx, Value::Use(Place::Env), r, a),
            None => {
                fx.emit(Stmt::Eval(rt("sim_args_count", vec![a.clone(), Value::Int(params.len() as i64)])));
                let vals = params.iter().enumerate().map(|(k, &p)| self.open_param(&mut fx, a.clone(), k, p)).collect();
                self.call_actual(&mut fx, actual, vals, &params)
            }
        };
        self.finish_adapter(fx, id, call, own, result)
    }

    /// Returns `call`, of type `own`, from an adapter of result type
    /// `result`: dropped for an untyped one, cast for a reference.
    fn finish_adapter(&mut self, mut fx: Fx, id: FuncId, call: Value, own: hir::Ty, result: hir::Ty) -> FuncId {
        if result == hir::Ty::Void {
            fx.emit(Stmt::Eval(call));
            fx.terminate(Term::Return(None));
        } else {
            let v = if own == result { call } else { Value::Cast(self.sir_ty(result), Box::new(call)) };
            fx.terminate(Term::Return(Some(v)));
        }
        self.m.functions[id] = fx.f;
        id
    }

    /// In an open adapter, the value for the formal parameter `p` taken
    /// from parameter `k` of those described in `args`.
    fn open_param(&mut self, fx: &mut Fx, args: Value, k: usize, p: VarId) -> Value {
        let var = &self.hir.vars[p];
        let (ty, by_value) = (var.ty, var.kind == VarKind::Param(hir::ParamMode::Value));
        let ki = Value::Int(k as i64);
        let unsupported = |fx: &mut Fx, t: Ty| {
            fx.emit(Stmt::Eval(rt("sim_args_unsupported", vec![args.clone(), ki.clone()])));
            Value::use_local(fx.temp(t))
        };
        if var.kind == VarKind::Param(hir::ParamMode::Name) {
            return match ty {
                hir::Ty::Label => unsupported(fx, Ty::Name),
                hir::Ty::Array(e) => {
                    let [code, q] = self.type_code(e.ty());
                    rt("sim_args_get_array_name", vec![args.clone(), ki, code, q])
                }
                _ => {
                    let [code, q] = self.type_code(ty);
                    rt("sim_args_get_name", vec![args.clone(), ki, code, q])
                }
            };
        }
        match ty {
            hir::Ty::Proc(s) => {
                let s = &self.hir.sigs[s];
                if s.switch {
                    return unsupported(fx, Ty::Closure);
                }
                let (open, result) = (s.open, s.result);
                let [code, q] = self.type_code(result);
                let c = rt("sim_args_get_proc", vec![args.clone(), ki, code, q]);
                if open {
                    return c;
                }
                let hir::Ty::Proc(sig) = ty else { unreachable!() };
                let f = self.reopen(sig, result);
                Value::MakeClosure { f, env: Box::new(rt("sim_closure_box", vec![c])) }
            }
            hir::Ty::Label => unsupported(fx, Ty::Label),
            hir::Ty::Array(e) => {
                let [code, q] = self.type_code(e.ty());
                let a = rt("sim_args_get_array", vec![args.clone(), ki, code, q]);
                if by_value {
                    rt("sim_array_copy", vec![a])
                } else {
                    a
                }
            }
            hir::Ty::Ref(c) => {
                let q = c.map_or(Value::Null, Value::ClassDesc);
                Value::Cast(self.sir_ty(ty), Box::new(rt("sim_args_get_ref", vec![args.clone(), ki, q])))
            }
            hir::Ty::Text if by_value => rt("sim_copy", vec![rt("sim_args_get_text", vec![args.clone(), ki])]),
            _ => rt(open_get(ty), vec![args.clone(), ki]),
        }
    }

    /// `R f(void *env, P1 p1, ...)` for the signature `sig`, whose env holds
    /// the closure of a formal procedure specified by its type alone, of
    /// type `result`: describes its parameters for that closure and calls
    /// it.
    fn reopen(&mut self, sig: hir::SigId, result: hir::Ty) -> FuncId {
        let name = format!("{}_reopen{}", self.m.name, self.m.functions.len());
        let id = self.placeholder(name, FuncKind::Proc, 0);
        let mut fx = self.new_fx(id, self.hir.main);
        let s = &self.hir.sigs[sig];
        let (params, want) = (s.params.clone(), s.result);
        fx.f.env = Some(Ty::Opaque);
        for (i, &p) in params.iter().enumerate() {
            fx.f.params.push((format!("_p{}", i), self.var_ty(p)));
        }
        fx.f.result = self.sir_ty(want);
        let vals: Vec<Value> = (0..params.len()).map(|i| Value::Use(Place::Param(i))).collect();
        let a = self.pack_args(&mut fx, vals, &params);
        let call = self.call_open(&mut fx, Value::Use(Place::Env), result, a);
        self.finish_adapter(fx, id, call, result, want)
    }

    /// A call through the boxed closure `boxed` of a procedure specified by
    /// its type alone, of type `result`, with the parameters `args`
    /// describes.
    fn call_open(&mut self, fx: &mut Fx, boxed: Value, result: hir::Ty, args: Value) -> Value {
        let c = fx.temp(Ty::Closure);
        fx.emit(Stmt::Assign(Place::Local(c), rt("sim_closure_unbox", vec![boxed])));
        Value::CallClosure { closure: Box::new(Value::use_local(c)), params: vec![Ty::Opaque], result: self.sir_ty(result), args: vec![args] }
    }

    /// The values `vals` of the formal parameters `params`, described for a
    /// procedure specified by its type alone, in a local.
    fn pack_args(&mut self, fx: &mut Fx, vals: Vec<Value>, params: &[VarId]) -> Value {
        let a = fx.temp(Ty::Opaque);
        fx.emit(Stmt::Assign(Place::Local(a), rt("sim_args_new", vec![Value::Int(params.len() as i64)])));
        let a = Value::use_local(a);
        for (k, (v, &p)) in vals.into_iter().zip(params).enumerate() {
            let var = &self.hir.vars[p];
            let ki = Value::Int(k as i64);
            let ty = var.ty;
            let by_name = var.kind == VarKind::Param(hir::ParamMode::Name);
            let call = if by_name && ty == hir::Ty::Label {
                rt("sim_args_unsupported", vec![a.clone(), ki])
            } else if let (true, hir::Ty::Array(e)) = (by_name, ty) {
                let [code, q] = self.type_code(e.ty());
                let arr = Value::CallName { name: Box::new(v), ty: Ty::Array, op: 0, arg: Box::new(Value::Null), loc: Box::new(Value::Null) };
                rt("sim_args_array", vec![a.clone(), ki, code, q, arr])
            } else if by_name {
                let [code, q] = self.type_code(ty);
                rt("sim_args_name", vec![a.clone(), ki, code, q, v])
            } else {
                match ty {
                    hir::Ty::Proc(s) if self.hir.sigs[s].switch => rt("sim_args_unsupported", vec![a.clone(), ki]),
                    hir::Ty::Proc(s) => {
                        let s = &self.hir.sigs[s];
                        let (open, result) = (s.open, s.result);
                        let c = if open {
                            v
                        } else {
                            let f = self.open_adapter(hir::ProcActual::Formal { var: p, via: self.hir.main }, result);
                            Value::MakeClosure { f, env: Box::new(rt("sim_closure_box", vec![v])) }
                        };
                        let [code, q] = self.type_code(result);
                        rt("sim_args_proc", vec![a.clone(), ki, code, q, c])
                    }
                    hir::Ty::Label => rt("sim_args_unsupported", vec![a.clone(), ki]),
                    hir::Ty::Array(e) => {
                        let [code, q] = self.type_code(e.ty());
                        rt("sim_args_array", vec![a.clone(), ki, code, q, v])
                    }
                    hir::Ty::Ref(c) => {
                        let q = c.map_or(Value::Null, Value::ClassDesc);
                        rt("sim_args_put_ref", vec![a.clone(), ki, q, v])
                    }
                    _ => rt(open_put(ty), vec![a.clone(), ki, v]),
                }
            };
            fx.emit(Stmt::Eval(call));
        }
        a
    }

    /// The actual parameters of a call through a formal procedure specified
    /// by its type alone, described in a local: each a procedure, an array,
    /// or a name parameter of its own type.
    fn open_args(&mut self, fx: &mut Fx, args: &[hir::Expr]) -> Value {
        let a = fx.temp(Ty::Opaque);
        fx.emit(Stmt::Assign(Place::Local(a), rt("sim_args_new", vec![Value::Int(args.len() as i64)])));
        let a = Value::use_local(a);
        for (k, x) in args.iter().enumerate() {
            let ki = Value::Int(k as i64);
            let v = self.expr(fx, x);
            let call = match x.ty {
                hir::Ty::Proc(s) => {
                    let [code, q] = self.type_code(self.hir.sigs[s].result);
                    rt("sim_args_proc", vec![a.clone(), ki, code, q, v])
                }
                hir::Ty::Array(e) => {
                    let [code, q] = self.type_code(e.ty());
                    rt("sim_args_array", vec![a.clone(), ki, code, q, v])
                }
                t => {
                    let [code, q] = self.type_code(t);
                    rt("sim_args_name", vec![a.clone(), ki, code, q, v])
                }
            };
            fx.emit(Stmt::Eval(call));
        }
        a
    }

    /// A type as the runtime describes it for procedures specified by their
    /// type alone: its enum sim_type, and a reference's qualification.
    fn type_code(&self, t: hir::Ty) -> [Value; 2] {
        let code = match t {
            hir::Ty::Void => 0,
            hir::Ty::Int => 1,
            hir::Ty::Real => 2,
            hir::Ty::Bool => 3,
            hir::Ty::Char => 4,
            hir::Ty::Text => 5,
            hir::Ty::Ref(_) => 6,
            _ => unreachable!("no value of type {:?} is described", t),
        };
        let q = match t {
            hir::Ty::Ref(Some(c)) => Value::ClassDesc(c),
            _ => Value::Null,
        };
        [Value::Int(code), q]
    }

    /// A call of the procedure `actual`, from an adapter whose environment
    /// is the closure's: the procedure's enclosing frame or object, or for
    /// a formal procedure passed on its closure, boxed.  `args` are values
    /// of the formal parameters `params`.
    fn call_actual(&mut self, fx: &mut Fx, actual: hir::ProcActual, args: Vec<Value>, params: &[VarId]) -> Value {
        let env = Value::Use(Place::Env);
        match actual {
            hir::ProcActual::Decl { proc, .. } => {
                let pu = self.hir.unit(self.hir.procs[proc].parent);
                let env = if self.is_module_unit(pu) { Value::Null } else { self.cast_ptr(env, self.unit_struct[&pu]) };
                Value::Call { f: self.proc_func[proc], env: Some(Box::new(env)), args }
            }
            hir::ProcActual::Virtual { virt, .. } => {
                let v = &self.hir.virtuals[virt];
                Value::CallVirtual {
                    obj: Box::new(Value::Cast(Ty::Object, Box::new(env))),
                    slot: v.slot,
                    params: v.params.iter().map(|&p| self.var_ty(p)).collect(),
                    result: self.sir_ty(v.result),
                    args,
                }
            }
            hir::ProcActual::Switch { .. } => unreachable!("a switch is never adapted"),
            hir::ProcActual::Formal { var, .. } => {
                let hir::Ty::Proc(asig) = self.hir.vars[var].ty else { unreachable!() };
                let asig = &self.hir.sigs[asig];
                if asig.open {
                    let result = asig.result;
                    let a = self.pack_args(fx, args, params);
                    return self.call_open(fx, env, result, a);
                }
                let c = fx.temp(Ty::Closure);
                fx.emit(Stmt::Assign(Place::Local(c), rt("sim_closure_unbox", vec![env])));
                Value::CallClosure {
                    closure: Box::new(Value::use_local(c)),
                    params: asig.params.iter().map(|&p| self.var_ty(p)).collect(),
                    result: self.sir_ty(asig.result),
                    args,
                }
            }
        }
    }

    /// The closure C gets for a procedure: a callback adapter, `void
    /// f(void *env, sim_callarg *args, sim_callarg *result)`, which takes
    /// the parameters of `sig` from the array cim_call fills, calls the
    /// procedure and stores its result; with the procedure's environment.
    fn callback_closure(&mut self, fx: &mut Fx, actual: hir::ProcActual, obj: Option<&hir::Expr>, sig: hir::SigId) -> Value {
        let env = match actual {
            hir::ProcActual::Formal { var, via } => rt("sim_closure_box", vec![Value::Use(self.var_place(fx, var, via))]),
            _ => self.actual_env(fx, actual, obj),
        };
        let name = format!("{}_callback{}", self.m.name, self.m.functions.len());
        let id = self.placeholder(name, FuncKind::Proc, 0);
        let mut afx = self.new_fx(id, self.hir.main);
        afx.f.env = Some(Ty::Opaque);
        afx.f.params = vec![("_args".into(), Ty::Opaque), ("_result".into(), Ty::Opaque)];
        let sig = &self.hir.sigs[sig];
        let result = sig.result;
        let args = sig
            .params
            .iter()
            .enumerate()
            .map(|(i, &p)| rt(callarg("sim_callarg", self.hir.vars[p].ty), vec![Value::Use(Place::Param(0)), Value::Int(i as i64)]))
            .collect();
        let params = sig.params.clone();
        let call = self.call_actual(&mut afx, actual, args, &params);
        let stmt = if result == hir::Ty::Void {
            call
        } else {
            rt(callarg("sim_callresult", result), vec![Value::Use(Place::Param(1)), call])
        };
        afx.emit(Stmt::Eval(stmt));
        afx.terminate(Term::Return(None));
        self.m.functions[id] = afx.f;
        Value::MakeClosure { f: id, env: Box::new(env) }
    }

    /// The initial value of a variable of the type.
    fn zero(&self, t: hir::Ty) -> Value {
        match t {
            hir::Ty::Int => Value::Int(0),
            hir::Ty::Real => Value::Real(0.0),
            hir::Ty::Bool => Value::Bool(false),
            hir::Ty::Char => Value::Char(0),
            hir::Ty::Text => Value::Notext,
            hir::Ty::Ref(_) | hir::Ty::Array(_) => Value::Null,
            hir::Ty::Label => Value::Label { frame: Box::new(Value::Null), index: 0 },
            hir::Ty::Proc(_) | hir::Ty::Void => unreachable!("no initial value of type {:?}", t),
        }
    }

    fn args(&mut self, fx: &mut Fx, params: &[VarId], args: &[hir::Expr]) -> Vec<Value> {
        let refs: Vec<&hir::Expr> = args.iter().collect();
        let vals = self.operands(fx, &refs);
        vals.into_iter()
            .zip(params.iter().zip(args))
            .map(|(v, (&p, a))| {
                let var = &self.hir.vars[p];
                let v = self.convert(v, a.ty, var.ty);
                let by_value = var.kind == VarKind::Param(hir::ParamMode::Value);
                match var.ty {
                    hir::Ty::Text if by_value => rt("sim_copy", vec![v]),
                    hir::Ty::Array(_) if by_value => rt("sim_array_copy", vec![v]),
                    _ => v,
                }
            })
            .collect()
    }

    fn binary(&mut self, fx: &mut Fx, op: ast::BinOp, lhs: &hir::Expr, rhs: &hir::Expr) -> Value {
        use ast::BinOp as B;
        if matches!(op, B::AndThen | B::OrElse) {
            let l = self.expr(fx, lhs);
            // Without effects on the right, C's && and || do the job; an
            // operand with effects may need statements, so it gets a branch.
            if !rhs.has_effects() {
                let r = self.expr(fx, rhs);
                let cop = if op == B::AndThen { BinOp::And } else { BinOp::Or };
                return Value::Binop(cop, Box::new(l), Box::new(r));
            }
            let tmp = fx.temp(Ty::Bool);
            fx.emit(Stmt::Assign(Place::Local(tmp), l));
            let (eval_r, join) = (fx.new_block(), fx.new_block());
            let c = Value::use_local(tmp);
            if op == B::AndThen {
                fx.terminate(Term::Branch(c, eval_r, join));
            } else {
                fx.terminate(Term::Branch(c, join, eval_r));
            }
            fx.switch_to(eval_r);
            let r = self.expr(fx, rhs);
            fx.emit(Stmt::Assign(Place::Local(tmp), r));
            fx.terminate(Term::Jump(join));
            fx.switch_to(join);
            return Value::use_local(tmp);
        }
        let v = self.operands(fx, &[lhs, rhs]);
        let (l, mut r) = (v[0].clone(), v[1].clone());
        // `and` and `or` evaluate both operands; C's && and || would not.
        if matches!(op, B::And | B::Or | B::Imp) && rhs.has_effects() {
            r = fx.spill(r, Ty::Bool);
        }
        let bin = |op: BinOp, l: Value, r: Value| Value::Binop(op, Box::new(l), Box::new(r));
        let cmp = |op: B| match op {
            B::Eq => BinOp::Eq,
            B::Ne => BinOp::Ne,
            B::Lt => BinOp::Lt,
            B::Le => BinOp::Le,
            B::Gt => BinOp::Gt,
            B::Ge => BinOp::Ge,
            _ => unreachable!(),
        };
        let lt = lhs.ty;
        match op {
            B::Add => bin(BinOp::Add, l, r),
            B::Sub => bin(BinOp::Sub, l, r),
            B::Mul => bin(BinOp::Mul, l, r),
            B::Div => bin(BinOp::Div, l, r),
            B::IntDiv => rt("sim_idiv", vec![l, r]),
            B::Pow => match (lt, rhs.ty) {
                (hir::Ty::Int, hir::Ty::Int) => rt("sim_powii", vec![l, r]),
                (_, hir::Ty::Int) => rt("sim_powri", vec![l, r]),
                _ => rt("sim_powrr", vec![l, Value::Cast(Ty::Real, Box::new(r))]),
            },
            B::Concat => rt("sim_concat", vec![l, r]),
            B::Eq | B::Ne | B::Lt | B::Le | B::Gt | B::Ge => {
                if lt == hir::Ty::Text {
                    bin(cmp(op), rt("sim_textcmp", vec![l, r]), Value::Int(0))
                } else {
                    bin(cmp(op), l, r)
                }
            }
            B::RefEq | B::RefNe => {
                let c = if op == B::RefEq { BinOp::Eq } else { BinOp::Ne };
                if lt == hir::Ty::Text {
                    let same = rt("sim_textsame", vec![l, r]);
                    if op == B::RefEq {
                        same
                    } else {
                        Value::Unop(UnOp::Not, Box::new(same))
                    }
                } else {
                    let obj = |v: Value| if matches!(v, Value::Null) { v } else { Value::Cast(Ty::Object, Box::new(v)) };
                    bin(c, obj(l), obj(r))
                }
            }
            B::And => bin(BinOp::And, l, r),
            B::Or => bin(BinOp::Or, l, r),
            B::Imp => bin(BinOp::Or, Value::Unop(UnOp::Not, Box::new(l)), r),
            B::Eqv => bin(BinOp::Eq, l, r),
            B::AndThen | B::OrElse => unreachable!(),
        }
    }

    fn builtin(&mut self, fx: &mut Fx, f: Builtin, args: &[hir::Expr], ty: hir::Ty) -> Value {
        use Builtin::*;
        // Text attributes that change the text's position take its address.
        let by_ptr = matches!(
            f,
            TSetPos
                | TGetChar
                | TPutChar
                | TPutInt
                | TPutFix
                | TPutReal
                | TGetInt
                | TGetReal
                | TGetFrac
                | TPutFrac
                | FileOutImage
                | FileBreakOutImage
                | FileOutChar
                | FileOutText
                | FileOutInt
                | FileOutFix
                | FileOutReal
                | FileInImage
                | FileInChar
                | FileLastItem
                | FileInInt
                | FileInReal
                | FileInText
                | FileInFrac
                | FileOutFrac
                | FileInRecord
                | FileOutRecord
        );
        // A text the operation changes the position of, reached by name, is
        // worked on in a temporary stored back afterwards.
        let mut writeback = None;
        let mut vals: Vec<Value> = if by_ptr {
            let place = match &args[0].kind {
                hir::ExprKind::Var { .. } | hir::ExprKind::Field { .. } | hir::ExprKind::Index { .. } => {
                    self.place(fx, &args[0])
                }
                kind => {
                    let v = self.expr(fx, &args[0]);
                    let t = fx.temp(Ty::Text);
                    fx.emit(Stmt::Assign(Place::Local(t), v));
                    if matches!(kind, hir::ExprKind::NameParam { .. }) {
                        writeback = Some(t);
                    }
                    Place::Local(t)
                }
            };
            let refs: Vec<&hir::Expr> = args[1..].iter().collect();
            let mut v = vec![Value::AddrOf(place)];
            v.extend(self.operands(fx, &refs));
            v
        } else {
            let refs: Vec<&hir::Expr> = args.iter().collect();
            self.operands(fx, &refs)
        };
        let real = args.first().is_some_and(|a| a.ty == hir::Ty::Real);
        let name = match f {
            Blanks => "sim_blanks",
            Copy => "sim_copy",
            Abs => {
                if real {
                    "fabs"
                } else {
                    "sim_absi"
                }
            }
            Sign => {
                if real {
                    "sim_signr"
                } else {
                    "sim_signi"
                }
            }
            Entier => "sim_entier",
            Mod => "sim_mod",
            Rem => "sim_rem",
            Sqrt => "sim_sqrt",
            Sin => "sin",
            Cos => "cos",
            Tan => "tan",
            ArcTan => "atan",
            Exp => "exp",
            Ln => "sim_ln",
            Log10 => "sim_log10",
            Max | Min => {
                let real = ty == hir::Ty::Real;
                match (f == Max, real) {
                    (true, true) => "fmax",
                    (true, false) => "sim_maxi",
                    (false, true) => "fmin",
                    (false, false) => "sim_mini",
                }
            }
            Char => "sim_tochar",
            Rank => "sim_rank",
            IsoChar => "sim_tochar",
            IsoRank => "sim_rank",
            Letter => "sim_letter",
            Digit => "sim_digit",
            Upcase => "sim_upcase",
            Lowcase => "sim_lowcase",
            Error => "sim_user_error",
            LowerBound => "sim_lowerbound",
            UpperBound => "sim_upperbound",
            AddEpsilon => "sim_addepsilon",
            SubEpsilon => "sim_subepsilon",
            LowTen => "sim_lowten",
            DecimalMark => "sim_decimalmark",
            CoTan => "sim_cotan",
            ArcSin => "sim_arcsin",
            ArcCos => "sim_arccos",
            ArcTan2 => "sim_arctan2",
            SinH => "sinh",
            CosH => "cosh",
            TanH => "tanh",
            DateTime => "sim_datetime",
            CpuTime => "sim_cputime",
            ClockTime => "sim_clocktime",
            Draw => "sim_draw",
            RandInt => "sim_randint",
            Uniform => "sim_uniform",
            Normal => "sim_normal",
            NegExp => "sim_negexp",
            Poisson => "sim_poisson",
            Erlang => "sim_erlang",
            Discrete => "sim_discrete",
            Linear => "sim_linear",
            HistD => "sim_histd",
            HistO => "sim_histo",
            SourceLine | MaxRank | MaxInt | MinInt | MaxReal | MinReal | MaxLongReal | MinLongReal | SimulaId => {
                unreachable!("lowered as a value")
            }
            Detach => "sim_detach",
            Argc => "sim_argc",
            Argv => "sim_argv",
            SysEnvArgument => "sim_sysenv_argument",
            SysEnvCount => "sim_sysenv_envcount",
            SysEnvName => "sim_sysenv_envname",
            SysEnvValue => "sim_sysenv_envvalue",
            SysIn => "sim_sysin",
            SysOut => "sim_sysout",
            FileStd => "sim_file_std",
            FileOpen => "sim_file_open",
            FileClose => "sim_file_close",
            FileSetAccess => "sim_file_setaccess",
            FilePaging => "sim_file_paging",
            FileLine => "sim_file_line",
            FilePage => "sim_file_page",
            FileEject => "sim_file_eject",
            FileCheckpoint => "sim_file_checkpoint",
            FileLocate => "sim_file_locate",
            FileLocation => "sim_file_location",
            FileLastLoc => "sim_file_lastloc",
            FileMaxLoc => "sim_file_maxloc",
            FileDeleteImage => "sim_file_deleteimage",
            FileLock => "sim_file_lock",
            FileUnlock => "sim_file_unlock",
            FileLocked => "sim_file_locked",
            FileInByte => "sim_file_inbyte",
            FileOutByte => "sim_file_outbyte",
            FileInBytes => "sim_file_inbytes",
            FileOutBytes => "sim_file_outbytes",
            FileInFrac => "sim_file_infrac",
            FileOutFrac => "sim_file_outfrac",
            FileInRecord => "sim_file_inrecord",
            FileOutRecord => "sim_file_outrecord",
            FileOutImage => "sim_file_outimage",
            FileBreakOutImage => "sim_file_breakoutimage",
            FileOutChar => "sim_file_outchar",
            FileOutText => "sim_file_outtext",
            FileOutInt => "sim_file_outint",
            FileOutFix => "sim_file_outfix",
            FileOutReal => "sim_file_outreal",
            FileInImage => "sim_file_inimage",
            FileEndFile => "sim_file_endfile",
            FileInChar => "sim_file_inchar",
            FileLastItem => "sim_file_lastitem",
            FileInInt => "sim_file_inint",
            FileInReal => "sim_file_inreal",
            FileInText => "sim_file_intext",
            SetSysFiles => "sim_set_sysfiles",
            Resume => "sim_resume",
            Call => "sim_call",
            TLength => "sim_t_length",
            TPos => "sim_t_pos",
            TSetPos => "sim_t_setpos",
            TMore => "sim_t_more",
            TGetChar => "sim_t_getchar",
            TPutChar => "sim_t_putchar",
            TSub => "sim_t_sub",
            TStrip => "sim_t_strip",
            TStart => "sim_t_start",
            TMain => "sim_t_main",
            TConstant => "sim_t_constant",
            TPutInt => "sim_t_putint",
            TPutFix => "sim_t_putfix",
            TPutReal => "sim_t_putreal",
            TGetInt => "sim_t_getint",
            TGetReal => "sim_t_getreal",
            TGetFrac => "sim_t_getfrac",
            TPutFrac => "sim_t_putfrac",
        };
        if matches!(f, SysIn | SysOut) {
            return Value::Cast(self.sir_ty(ty), Box::new(rt(name, vals)));
        }
        if matches!(f, Max | Min) && ty == hir::Ty::Real {
            vals = vals.into_iter().map(|v| Value::Cast(Ty::Real, Box::new(v))).collect();
        }
        // The stream of a random drawing, last, is advanced where it is.
        if matches!(f, Draw | RandInt | Uniform | Normal | NegExp | Poisson | Erlang | Discrete | Linear | HistD) {
            let Some(Value::Use(p)) = vals.pop() else { unreachable!("the checker lets only a variable be a stream") };
            vals.push(Value::AddrOf(p));
        }
        let call = rt(name, vals);
        let Some(t) = writeback else { return call };
        let result = if ty == hir::Ty::Void {
            fx.emit(Stmt::Eval(call));
            Value::Int(0)
        } else {
            fx.spill(call, self.sir_ty(ty))
        };
        self.store(fx, &args[0], AssignOp::Ref, Value::use_local(t), hir::Ty::Text);
        result
    }
}

/// The runtime function taking a value of the type from the parameters of
/// a procedure specified by its type alone.
fn open_get(t: hir::Ty) -> &'static str {
    match t {
        hir::Ty::Int => "sim_args_get_int",
        hir::Ty::Real => "sim_args_get_real",
        hir::Ty::Bool => "sim_args_get_bool",
        hir::Ty::Char => "sim_args_get_char",
        _ => "sim_args_get_text",
    }
}

/// The runtime function describing a value of the type as a parameter of
/// a procedure specified by its type alone.
fn open_put(t: hir::Ty) -> &'static str {
    match t {
        hir::Ty::Int => "sim_args_put_int",
        hir::Ty::Real => "sim_args_put_real",
        hir::Ty::Bool => "sim_args_put_bool",
        hir::Ty::Char => "sim_args_put_char",
        _ => "sim_args_put_text",
    }
}

/// The name of the runtime function reading (`sim_callarg_*`) or writing
/// (`sim_callresult_*`) a value of the type in cim_call's argument array.
fn callarg(base: &str, t: hir::Ty) -> &'static str {
    let names: [&'static str; 5] = match base {
        "sim_callarg" => ["sim_callarg_int", "sim_callarg_real", "sim_callarg_bool", "sim_callarg_char", "sim_callarg_text"],
        _ => ["sim_callresult_int", "sim_callresult_real", "sim_callresult_bool", "sim_callresult_char", "sim_callresult_text"],
    };
    match t {
        hir::Ty::Int => names[0],
        hir::Ty::Real => names[1],
        hir::Ty::Bool => names[2],
        hir::Ty::Char => names[3],
        _ => names[4],
    }
}

/// The units declaring procedures that are passed to external C
/// procedures.
fn to_c_units(hir: &Hir, out: &mut Vec<ScopeId>) {
    fn expr(hir: &Hir, e: &hir::Expr, out: &mut Vec<ScopeId>) {
        use hir::ExprKind as E;
        if let E::Call { proc, args, .. } = &e.kind {
            if hir.procs[*proc].external.is_some() {
                for a in args {
                    if let E::ProcValue { actual: hir::ProcActual::Decl { proc: q, .. }, obj: None, .. } = a.kind {
                        out.push(hir.unit(hir.procs[q].parent));
                    }
                }
            }
        }
        match &e.kind {
            E::Field { obj, .. } | E::Convert(obj) | E::Unary { expr: obj, .. } => expr(hir, obj, out),
            E::Qua { obj, .. } | E::Is { obj, .. } | E::In { obj, .. } => expr(hir, obj, out),
            E::Index { array, index } => {
                expr(hir, array, out);
                index.iter().for_each(|i| expr(hir, i, out));
            }
            E::Call { obj, args, .. } | E::VirtualCall { obj, args, .. } => {
                if let Some(o) = obj {
                    expr(hir, o, out);
                }
                args.iter().for_each(|a| expr(hir, a, out));
            }
            E::CallFormal { args, .. } | E::New { args, .. } | E::Builtin { args, .. } => {
                args.iter().for_each(|a| expr(hir, a, out))
            }
            E::Binary { lhs, rhs, .. } => {
                expr(hir, lhs, out);
                expr(hir, rhs, out);
            }
            E::Cond { cond, then, els } => {
                expr(hir, cond, out);
                expr(hir, then, out);
                expr(hir, els, out);
            }
            E::Thunk { get, .. } => expr(hir, get, out),
            E::SwitchElem { index, .. } => expr(hir, index, out),
            _ => {}
        }
    }
    fn stmts(hir: &Hir, ss: &[hir::Stmt], out: &mut Vec<ScopeId>) {
        for s in ss {
            match &s.kind {
                hir::StmtKind::Assign { targets, value, .. } => {
                    targets.iter().for_each(|t| expr(hir, t, out));
                    expr(hir, value, out);
                }
                hir::StmtKind::Expr(e) | hir::StmtKind::Goto(e) => expr(hir, e, out),
                hir::StmtKind::If { cond, then, els } => {
                    expr(hir, cond, out);
                    stmts(hir, then, out);
                    stmts(hir, els, out);
                }
                hir::StmtKind::While { cond, body } => {
                    expr(hir, cond, out);
                    stmts(hir, body, out);
                }
                hir::StmtKind::For { var, elems, body, .. } => {
                    expr(hir, var, out);
                    for el in elems {
                        match el {
                            hir::ForElem::Expr(e) => expr(hir, e, out),
                            hir::ForElem::StepUntil { init, step, until } => {
                                expr(hir, init, out);
                                expr(hir, step, out);
                                expr(hir, until, out);
                            }
                            hir::ForElem::While { value, cond } => {
                                expr(hir, value, out);
                                expr(hir, cond, out);
                            }
                        }
                    }
                    stmts(hir, body, out);
                }
                hir::StmtKind::Block { body, .. } => stmts(hir, body, out),
                hir::StmtKind::Inner | hir::StmtKind::Label(_) => {}
            }
        }
    }
    stmts(hir, &hir.main_body, out);
    hir.procs.iter().for_each(|p| stmts(hir, &p.body, out));
    hir.classes.iter().for_each(|c| stmts(hir, &c.body, out));
}

/// The sign of a constant step, if the step is a constant.
fn step_sign(e: &hir::Expr) -> Option<i32> {
    match &e.kind {
        hir::ExprKind::Int(v) => Some(v.signum() as i32),
        hir::ExprKind::Real(v) => Some(if *v < 0.0 { -1 } else { 1 }),
        hir::ExprKind::Convert(x) => step_sign(x),
        hir::ExprKind::Unary { op: ast::UnOp::Neg, expr } => step_sign(expr).map(|s| -s),
        _ => None,
    }
}

/// A function other than any unit's own: a switch or a thunk.
const ELSEWHERE: ScopeId = usize::MAX;

/// Variable uses, each with the function (named by its unit) using it, and
/// the labels that must be reachable by unwinding.
struct Uses<'h> {
    hir: &'h Hir,
    vars: Vec<(VarId, ScopeId)>,
    nonlocal: HashSet<hir::LabelId>,
    /// The units that thunks take as environment.
    thunk_units: Vec<ScopeId>,
    /// The classes whose objects `detach` is applied to.
    detaching: HashSet<ClassId>,
}

impl Uses<'_> {
    fn stmts(&mut self, ss: &[hir::Stmt], func: ScopeId) {
        for s in ss {
            self.stmt(s, func);
        }
    }

    fn stmt(&mut self, s: &hir::Stmt, func: ScopeId) {
        match &s.kind {
            hir::StmtKind::Assign { targets, value, .. } => {
                targets.iter().for_each(|t| self.expr(t, func));
                self.expr(value, func);
            }
            hir::StmtKind::Expr(e) => self.expr(e, func),
            hir::StmtKind::If { cond, then, els } => {
                self.expr(cond, func);
                self.stmts(then, func);
                self.stmts(els, func);
            }
            hir::StmtKind::While { cond, body } => {
                self.expr(cond, func);
                self.stmts(body, func);
            }
            hir::StmtKind::For { var, elems, body, .. } => {
                self.expr(var, func);
                for el in elems {
                    match el {
                        hir::ForElem::Expr(e) => self.expr(e, func),
                        hir::ForElem::StepUntil { init, step, until } => {
                            self.expr(init, func);
                            self.expr(step, func);
                            self.expr(until, func);
                        }
                        hir::ForElem::While { value, cond } => {
                            self.expr(value, func);
                            self.expr(cond, func);
                        }
                    }
                }
                self.stmts(body, func);
            }
            hir::StmtKind::Block { body, .. } => self.stmts(body, func),
            hir::StmtKind::Goto(e) => {
                // A jump to a label of the same function is a plain jump.
                if let hir::ExprKind::Label { label, .. } = e.kind {
                    let ls = self.hir.labels[label].scope;
                    if self.hir.scopes[ls].func == func {
                        return;
                    }
                }
                self.expr(e, func);
            }
            hir::StmtKind::Inner | hir::StmtKind::Label(_) => {}
        }
    }

    fn expr(&mut self, e: &hir::Expr, func: ScopeId) {
        use hir::ExprKind as E;
        match &e.kind {
            E::Var { var, .. } => self.vars.push((*var, func)),
            E::Field { obj, .. } | E::Convert(obj) | E::Unary { expr: obj, .. } => self.expr(obj, func),
            E::Index { array, index } => {
                self.expr(array, func);
                index.iter().for_each(|i| self.expr(i, func));
            }
            E::Qua { obj, .. } | E::Is { obj, .. } | E::In { obj, .. } => self.expr(obj, func),
            E::Call { obj, args, .. } | E::VirtualCall { obj, args, .. } => {
                if let Some(o) = obj {
                    self.expr(o, func);
                }
                args.iter().for_each(|a| self.expr(a, func));
            }
            E::Builtin { f: Builtin::Detach, args } => {
                if let hir::Ty::Ref(Some(class)) = args[0].ty {
                    self.detaching.insert(class);
                }
                self.expr(&args[0], func);
            }
            E::New { args, .. } | E::Builtin { args, .. } => args.iter().for_each(|a| self.expr(a, func)),
            E::Binary { lhs, rhs, .. } => {
                self.expr(lhs, func);
                self.expr(rhs, func);
            }
            E::Cond { cond, then, els } => {
                self.expr(cond, func);
                self.expr(then, func);
                self.expr(els, func);
            }
            E::Label { label, .. } => {
                self.nonlocal.insert(*label);
            }
            E::SwitchElem { index, .. } => self.expr(index, func),
            E::NameParam { var, .. } => self.vars.push((*var, func)),
            E::CallFormal { var, args, .. } => {
                self.vars.push((*var, func));
                args.iter().for_each(|a| self.expr(a, func));
            }
            E::ProcValue { actual: hir::ProcActual::Formal { var, .. }, .. } => self.vars.push((*var, func)),
            E::ProcValue { obj: Some(o), .. } => self.expr(o, func),
            E::Thunk { get, target, via } => {
                self.thunk_units.push(*via);
                self.expr(get, ELSEWHERE);
                if let Some(t) = target {
                    self.expr(t, ELSEWHERE);
                }
            }
            _ => {}
        }
    }
}
