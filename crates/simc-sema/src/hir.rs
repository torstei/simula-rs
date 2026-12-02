//! The checked program: every name resolved, every expression typed, every
//! implicit conversion explicit.

use simc_syntax::ast::{AssignOp, BinOp, UnOp};
use simc_syntax::Span;
use std::collections::{HashMap, HashSet};

pub type ScopeId = usize;
pub type VarId = usize;
pub type ProcId = usize;
pub type ClassId = usize;
pub type VirtId = usize;
pub type LabelId = usize;
pub type SwitchId = usize;
pub type SigId = usize;
pub type ModuleId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Int,
    Real,
    Bool,
    Char,
    Text,
    /// `Ref(None)` is the type of `none`, compatible with every reference.
    Ref(Option<ClassId>),
    /// An array of any number of dimensions; the number is checked at run
    /// time where the declaration is not in sight.
    Array(Elem),
    /// The value of a designational expression: a label and the activation
    /// of the block it belongs to.
    Label,
    /// A formal procedure of the signature given.
    Proc(SigId),
    Void,
}

/// The element type of an array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elem {
    Int,
    Real,
    Bool,
    Char,
    Text,
    Ref(Option<ClassId>),
}

impl Elem {
    pub fn ty(self) -> Ty {
        match self {
            Elem::Int => Ty::Int,
            Elem::Real => Ty::Real,
            Elem::Bool => Ty::Bool,
            Elem::Char => Ty::Char,
            Elem::Text => Ty::Text,
            Elem::Ref(c) => Ty::Ref(c),
        }
    }

    pub fn of(t: Ty) -> Option<Elem> {
        Some(match t {
            Ty::Int => Elem::Int,
            Ty::Real => Elem::Real,
            Ty::Bool => Elem::Bool,
            Ty::Char => Elem::Char,
            Ty::Text => Elem::Text,
            Ty::Ref(c) => Elem::Ref(c),
            Ty::Array(_) | Ty::Label | Ty::Proc(_) | Ty::Void => return None,
        })
    }
}

impl Ty {
    pub fn is_arith(self) -> bool {
        matches!(self, Ty::Int | Ty::Real)
    }

    pub fn is_ref(self) -> bool {
        matches!(self, Ty::Ref(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    /// Where the standard procedures live; the parent of the main block.
    System,
    Main,
    /// A block nested in a procedure, class body or main block.  A block
    /// that declares procedures or classes is a unit of its own, with a
    /// fresh frame on each entry; otherwise its variables belong to the
    /// enclosing unit.
    Block,
    Proc(ProcId),
    Class(ClassId),
    /// The statement of an `inspect` clause, where the attributes of
    /// `class` are visible and denote those of the object in `var`.
    Connect { class: ClassId, var: VarId },
    /// The top level of a separately compiled module: its class and
    /// procedure declarations, which have no enclosing frame.
    Module(ModuleId),
    /// Around every program and module, as if they were inside `inspect
    /// sysin do inspect sysout do`: the attributes of `class`, those of
    /// sysout's if `out`, else sysin's.
    SysFile { class: ClassId, out: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Var(VarId),
    Proc(ProcId),
    Class(ClassId),
    /// A virtual procedure specified in a class.
    Virtual(VirtId),
    Label(LabelId),
    Switch(SwitchId),
    Builtin(crate::builtins::Builtin),
}

#[derive(Debug)]
pub struct Scope {
    pub kind: ScopeKind,
    pub parent: Option<ScopeId>,
    /// The nearest enclosing scope that has a frame: the main block, a
    /// procedure, a class, or a block that declares procedures or classes.
    pub unit: ScopeId,
    /// The nearest enclosing main block, procedure or class: the scope
    /// that becomes one function in the generated code.
    pub func: ScopeId,
    /// The module whose source the scope is in: 0 for the one compiled.
    pub module: ModuleId,
    pub names: HashMap<String, Binding>,
}

/// A class or procedure a module exports to C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Export {
    Proc(ProcId),
    Class(ClassId),
}

/// A procedure attribute exported with its class: a procedure declared at
/// that level, or a virtual procedure, called by the object's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Proc(ProcId),
    Virtual(VirtId),
}

/// A module whose declarations the compilation uses: first the program or
/// module compiled, then those it imports.
#[derive(Debug)]
pub struct ModuleInfo {
    /// The name of its source file and interface, and the prefix of its
    /// symbols in the generated code.
    pub name: String,
    /// The hash of its interface; empty for the one compiled.
    pub hash: String,
    /// Its top-level scope.
    pub scope: ScopeId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Local,
    /// A constant: assigned its value on entry to its block, and replaced
    /// by the value where used by name.
    Const,
    /// A procedure or class parameter, with its transmission mode resolved.
    Param(ParamMode),
    /// The result variable of a typed procedure.
    Result,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamMode {
    Value,
    Ref,
    /// The actual parameter is evaluated afresh at each use of the formal.
    Name,
}

#[derive(Debug)]
pub struct Var {
    pub name: String,
    /// Unique among the variables of its function, for use in generated code.
    pub c_name: String,
    pub ty: Ty,
    pub kind: VarKind,
    pub scope: ScopeId,
    pub unit: ScopeId,
    pub span: Span,
}

#[derive(Debug)]
pub struct Proc {
    pub name: String,
    pub c_name: String,
    pub result: Ty,
    pub params: Vec<VarId>,
    pub result_var: Option<VarId>,
    /// The procedure's own scope, holding its parameters.
    pub scope: ScopeId,
    /// The scope it is declared in.
    pub parent: ScopeId,
    pub body: Vec<Stmt>,
    /// The scope of the body, when the body is a block with declarations.
    pub body_scope: Option<ScopeId>,
    /// The virtual procedure this declaration matches, if it is an
    /// attribute of a class with a virtual of the same name.
    pub virt: Option<VirtId>,
    /// For an external C procedure: the C function's name.  Its simple
    /// parameters by reference are passed as pointers.
    pub external: Option<String>,
    pub span: Span,
}

/// What a virtual part specifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtKind {
    Proc,
    Label,
    Switch,
}

#[derive(Debug)]
pub struct Virtual {
    pub name: String,
    pub kind: VirtKind,
    /// The class whose virtual part specifies it.
    pub class: ClassId,
    /// Index into the class descriptors' tables of virtual procedures.
    pub slot: u32,
    /// Formal parameters: those of the `is` specification, or else those
    /// of the matching declarations, which must all agree.  A virtual
    /// switch takes the subscript, a virtual label nothing.
    pub params: Vec<VarId>,
    /// `Ty::Label` for a virtual label or switch.
    pub result: Ty,
    pub span: Span,
}

#[derive(Debug)]
pub struct Class {
    pub name: String,
    pub c_name: String,
    pub prefix: Option<ClassId>,
    /// One-based length of the prefix chain: 1 for a class without prefix.
    pub depth: u32,
    /// Parameters of this level only; the prefix's come before them in `new`.
    pub params: Vec<VarId>,
    /// Attributes declared at this level: parameters, then body variables.
    pub attrs: Vec<VarId>,
    pub scope: ScopeId,
    pub parent: ScopeId,
    pub body: Vec<Stmt>,
    /// Whether the body contains `inner`; if not, it is implied at the end.
    pub has_inner: bool,
    /// The virtual procedures specified at this level.
    pub virtuals: Vec<VirtId>,
    /// Number of virtual slots, the prefixes' included.
    pub n_slots: u32,
    /// A prefixed block: an anonymous class whose body is the block,
    /// generated where the block stands.  Its prefix may be declared
    /// elsewhere, so the block keeps a static link of its own.
    pub block: bool,
    pub span: Span,
}

/// A label, declared by its occurrence in the statements of a block.
#[derive(Debug)]
pub struct Label {
    pub name: String,
    pub scope: ScopeId,
    /// The virtual label this declaration matches, if it is an attribute
    /// of a class with a virtual label of the same name.
    pub virt: Option<VirtId>,
    pub span: Span,
}

#[derive(Debug)]
pub struct Switch {
    pub name: String,
    pub c_name: String,
    pub scope: ScopeId,
    /// The virtual switch this declaration matches, if any.
    pub virt: Option<VirtId>,
    /// The designational expressions, selected from 1.
    pub elems: Vec<Expr>,
    pub span: Span,
}

/// The signature of a formal procedure, from its specification, or of a
/// formal switch: a function from an integer to a label.
#[derive(Debug)]
pub struct Sig {
    pub result: Ty,
    /// Formal parameters, belonging to no unit's storage.
    pub params: Vec<VarId>,
    pub switch: bool,
    /// Specified by its type alone: its parameters are those of the
    /// procedure passed, checked at run time, and `params` is empty.
    pub open: bool,
}

/// A procedure given as actual parameter, found through `via`.
#[derive(Debug, Clone, Copy)]
pub enum ProcActual {
    Decl { proc: ProcId, via: ScopeId },
    /// A virtual procedure, bound by the class of the object found.
    Virtual { virt: VirtId, via: ScopeId },
    /// A formal procedure or switch passed on.
    Formal { var: VarId, via: ScopeId },
    Switch { switch: SwitchId, via: ScopeId },
}

#[derive(Debug)]
pub struct Hir {
    pub scopes: Vec<Scope>,
    pub vars: Vec<Var>,
    pub procs: Vec<Proc>,
    pub classes: Vec<Class>,
    pub virtuals: Vec<Virtual>,
    pub labels: Vec<Label>,
    pub switches: Vec<Switch>,
    pub sigs: Vec<Sig>,
    pub modules: Vec<ModuleInfo>,
    /// Whether a module is compiled rather than a program; `main` is then
    /// its top-level scope, and `main_body` empty.
    pub is_module: bool,
    /// The environment's procedures making the system files and writing
    /// what is left in sysout, called at the start and end of a program.
    pub sys_start: Option<ProcId>,
    pub sys_stop: Option<ProcId>,
    /// What the module compiled exports to C, and the procedure attributes
    /// exported with each exported class: those C can call.
    pub exports: Vec<Export>,
    pub export_methods: Vec<(ClassId, Method)>,
    /// The attributes, by name, that each class's heading specifies as
    /// protected, and those it also hides from its subclasses.
    pub protected: HashMap<ClassId, HashSet<String>>,
    pub hidden: HashMap<ClassId, HashSet<String>>,
    pub main: ScopeId,
    pub main_body: Vec<Stmt>,
    /// The program's outermost block: `main`, or the block inside it when
    /// the system classes are declared around the program.
    pub program: ScopeId,
    /// Declared arrays in declaration order; each is created when its
    /// scope is entered.
    pub arrays: Vec<ArrayDecl>,
}

#[derive(Debug)]
pub struct ArrayDecl {
    pub var: VarId,
    /// Lower and upper bound of each dimension.
    pub bounds: Vec<(Expr, Expr)>,
}

impl Hir {
    /// Whether `sub` is `sup` or has it in its prefix chain.
    pub fn is_subclass(&self, sub: ClassId, sup: ClassId) -> bool {
        let mut c = Some(sub);
        while let Some(k) = c {
            if k == sup {
                return true;
            }
            c = self.classes[k].prefix;
        }
        false
    }

    /// The prefix chain from the outermost prefix down to `c`.
    pub fn chain(&self, c: ClassId) -> Vec<ClassId> {
        let mut v = Vec::new();
        let mut k = Some(c);
        while let Some(x) = k {
            v.push(x);
            k = self.classes[x].prefix;
        }
        v.reverse();
        v
    }

    /// Whether a declaration in scope `s` comes from an imported module,
    /// compiled separately.
    pub fn imported(&self, s: ScopeId) -> bool {
        self.scopes[s].module != 0
    }

    pub fn unit(&self, s: ScopeId) -> ScopeId {
        self.scopes[s].unit
    }

    /// The unit lexically enclosing unit `u`, or `None` at the main block.
    pub fn parent_unit(&self, u: ScopeId) -> Option<ScopeId> {
        let p = self.scopes[u].parent?;
        let pu = self.scopes[p].unit;
        match self.scopes[pu].kind {
            ScopeKind::System => None,
            _ => Some(pu),
        }
    }

    /// The class whose attributes a variable is, if any.
    pub fn var_class(&self, v: VarId) -> Option<ClassId> {
        match self.scopes[self.vars[v].unit].kind {
            ScopeKind::Class(c) => Some(c),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ForElem {
    Expr(Expr),
    StepUntil { init: Expr, step: Expr, until: Expr },
    While { value: Expr, cond: Expr },
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    /// `targets := value`; targets are assigned right to left.  The value
    /// is already converted to the type of every target.
    Assign { targets: Vec<Expr>, op: AssignOp, value: Expr },
    Expr(Expr),
    If { cond: Expr, then: Vec<Stmt>, els: Vec<Stmt> },
    While { cond: Expr, body: Vec<Stmt> },
    For { var: Expr, op: AssignOp, elems: Vec<ForElem>, body: Vec<Stmt> },
    /// A block with declarations; its variables are initialised on entry.
    Block { scope: ScopeId, body: Vec<Stmt> },
    Inner,
    /// The position of a label; the labelled statement follows.
    Label(LabelId),
    /// A jump to the label a designational expression gives.
    Goto(Expr),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Real(f64),
    Bool(bool),
    Char(u8),
    Text(Vec<u8>),
    None,
    Notext,
    /// A variable reached lexically; `via` is the unit through which it was
    /// found (a subclass's unit for an attribute of a prefix).
    Var { var: VarId, via: ScopeId },
    /// A name parameter, used or assigned through its thunk.
    NameParam { var: VarId, via: ScopeId },
    /// The actual parameter for a name parameter of type `ty`: `get` is
    /// the actual converted to that type, `target` the actual itself when
    /// it can be assigned to.  The environment is the unit `via`.
    Thunk { get: Box<Expr>, target: Option<Box<Expr>>, via: ScopeId },
    /// `obj.var`, a remote attribute.
    Field { obj: Box<Expr>, var: VarId },
    /// An array element; the subscripts are integers.
    Index { array: Box<Expr>, index: Vec<Expr> },
    /// A call of a declared procedure, either lexically (`obj` is `None`,
    /// the environment is found through `via`) or remotely through `obj`.
    Call { proc: ProcId, obj: Option<Box<Expr>>, via: ScopeId, args: Vec<Expr> },
    /// A call of a virtual procedure, bound by the class of the object:
    /// `obj`, or the object found through `via`.
    VirtualCall { virt: VirtId, obj: Option<Box<Expr>>, via: ScopeId, args: Vec<Expr> },
    Builtin { f: crate::builtins::Builtin, args: Vec<Expr> },
    Unary { op: UnOp, expr: Box<Expr> },
    /// Operands are converted to a common type; for relations `ty` is
    /// `Bool` and the operand type is the operands' own.
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    /// Converts to `ty`: integer to real, real to integer by rounding, or a
    /// text variable to its value.
    Convert(Box<Expr>),
    /// `new class(args)`; the environment is found through `via`.
    New { class: ClassId, via: ScopeId, args: Vec<Expr> },
    This { class: ClassId, via: ScopeId },
    /// `obj qua class`, also inserted where a reference is narrowed.
    Qua { obj: Box<Expr>, class: ClassId },
    Is { obj: Box<Expr>, class: ClassId },
    In { obj: Box<Expr>, class: ClassId },
    Cond { cond: Box<Expr>, then: Box<Expr>, els: Box<Expr> },
    /// A label, in the activation of its block found through `via`.
    Label { label: LabelId, via: ScopeId },
    /// A call of the formal procedure `var`.  For one specified by its
    /// type alone, each actual parameter is a `Thunk` of its own type, an
    /// array, or a `ProcValue` of an open signature.
    CallFormal { var: VarId, via: ScopeId, args: Vec<Expr> },
    /// A procedure as actual parameter for a formal of type `ty`; `adapt`
    /// when a typed procedure stands for an untyped formal.  `obj` is the
    /// object of a procedure attribute reached remotely or by inspect.
    ProcValue { actual: ProcActual, adapt: bool, obj: Option<Box<Expr>> },
    /// `s(index)`: the element of a switch, found through `via`.
    SwitchElem { switch: SwitchId, via: ScopeId, index: Box<Expr> },
}

impl Expr {
    /// Whether evaluating the expression may have side effects (or read
    /// state that another part of the expression could change), so that
    /// operands before it must be evaluated first.
    pub fn has_effects(&self) -> bool {
        match &self.kind {
            ExprKind::Call { .. }
            | ExprKind::VirtualCall { .. }
            | ExprKind::New { .. }
            | ExprKind::SwitchElem { .. }
            | ExprKind::NameParam { .. }
            | ExprKind::CallFormal { .. } => true,
            ExprKind::Builtin { f, args } => !f.is_pure() || args.iter().any(|a| a.has_effects()),
            ExprKind::Field { obj, .. } | ExprKind::Convert(obj) => obj.has_effects(),
            ExprKind::Index { array, index } => array.has_effects() || index.iter().any(|i| i.has_effects()),
            ExprKind::Unary { expr, .. } => expr.has_effects(),
            ExprKind::Binary { lhs, rhs, .. } => lhs.has_effects() || rhs.has_effects(),
            ExprKind::Qua { obj, .. } | ExprKind::Is { obj, .. } | ExprKind::In { obj, .. } => obj.has_effects(),
            ExprKind::Cond { cond, then, els } => cond.has_effects() || then.has_effects() || els.has_effects(),
            _ => false,
        }
    }
}
