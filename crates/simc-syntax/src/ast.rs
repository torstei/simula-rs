//! The abstract syntax tree, as parsed and before any checking.

use crate::source::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// Lower case, since Simula identifiers are case-insensitive.
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub block: Block,
}

/// A separately compiled module: class and procedure declarations, and the
/// external declarations of the modules they use.
#[derive(Clone, Debug)]
pub struct Module {
    pub decls: Vec<Decl>,
    /// For each declaration, whether it is marked `export`: made callable
    /// from C, through a generated header.
    pub exported: Vec<bool>,
}

/// What a source file holds.
#[derive(Clone, Debug)]
pub enum Unit {
    Program(Program),
    Module(Module),
}

#[derive(Clone, Debug)]
pub struct Block {
    /// A prefixed block (`Simulation begin ... end`) names its prefix class.
    pub prefix: Option<(Ident, Vec<Expr>)>,
    pub decls: Vec<Decl>,
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeSpec {
    Integer,
    ShortInteger,
    Real,
    LongReal,
    Boolean,
    Character,
    Text,
    Ref(Ident),
}

#[derive(Clone, Debug)]
pub struct Decl {
    pub kind: DeclKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum DeclKind {
    /// Variables, or constants where a value is given (`integer n = 10`).
    Var { ty: TypeSpec, names: Vec<(Ident, Option<Expr>)> },
    Array { ty: Option<TypeSpec>, segments: Vec<ArraySegment> },
    Switch { name: Ident, targets: Vec<Expr> },
    Proc(ProcDecl),
    Class(ClassDecl),
    /// `external class a, b = "lib/b.sim";` or `external procedure p;`: the
    /// modules of those names, whose declarations become visible here.  A
    /// type, as in `external integer procedure p;`, is the one the
    /// procedure must have.
    External { procedure: bool, ty: Option<TypeSpec>, items: Vec<ExternalItem> },
    /// `external C procedure name is <procedure heading>;;`: the C function
    /// `name`, spelt as written, called as the procedure declared.
    ExternalC { name: String, decl: ProcDecl },
}

/// A module named in an external declaration, with the string identifying
/// it, if one is given: `"<name>"` for a module built into simc, or else
/// the path of the module's file.
#[derive(Clone, Debug)]
pub struct ExternalItem {
    pub name: Ident,
    pub identification: Option<(String, Span)>,
}

#[derive(Clone, Debug)]
pub struct ArraySegment {
    pub names: Vec<Ident>,
    pub bounds: Vec<(Expr, Expr)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// No `value` or `name` given: value for simple types, reference otherwise.
    Default,
    Value,
    Name,
}

#[derive(Clone, Debug)]
pub enum ParamSpec {
    Simple(TypeSpec),
    Array(Option<TypeSpec>),
    /// `[type] procedure`; the optional signature comes from an `is` clause.
    Proc(Option<TypeSpec>, Option<Box<ProcDecl>>),
    Label,
    Switch,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: Ident,
    pub mode: Mode,
    pub spec: ParamSpec,
}

#[derive(Clone, Debug)]
pub struct ProcDecl {
    pub name: Ident,
    pub result: Option<TypeSpec>,
    pub params: Vec<Param>,
    pub body: Box<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct VirtualSpec {
    pub name: Ident,
    pub spec: ParamSpec,
}

/// `protected a, b;`, `hidden c;` or `hidden protected d;` in a class
/// heading.
#[derive(Clone, Debug)]
pub struct Protection {
    pub hidden: bool,
    pub protected: bool,
    pub names: Vec<Ident>,
}

#[derive(Clone, Debug)]
pub struct ClassDecl {
    pub name: Ident,
    pub prefix: Option<Ident>,
    pub params: Vec<Param>,
    pub protections: Vec<Protection>,
    pub virtuals: Vec<VirtualSpec>,
    pub body: Box<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Value, // :=
    Ref,   // :-
}

#[derive(Clone, Debug)]
pub enum ForElem {
    Expr(Expr),
    StepUntil { init: Expr, step: Expr, until: Expr },
    While { value: Expr, cond: Expr },
}

#[derive(Clone, Debug)]
pub struct WhenClause {
    pub class: Ident,
    pub body: Stmt,
}

/// Where an activation statement schedules its process.
#[derive(Clone, Debug)]
pub enum Activation {
    Direct,
    At { time: Expr, prior: bool },
    Delay { time: Expr, prior: bool },
    Before(Expr),
    After(Expr),
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Empty,
    /// `a := b := e`: every target gets the value, right to left.
    Assign { targets: Vec<Expr>, op: AssignOp, value: Expr },
    /// A procedure call, `new C(...)` or other expression used as statement.
    Expr(Expr),
    If { cond: Expr, then: Box<Stmt>, els: Option<Box<Stmt>> },
    While { cond: Expr, body: Box<Stmt> },
    For { var: Ident, op: AssignOp, elems: Vec<ForElem>, body: Box<Stmt> },
    Block(Block),
    Inner,
    Labeled { label: Ident, stmt: Box<Stmt> },
    Goto(Expr),
    Inspect { obj: Expr, do_: Option<Box<Stmt>>, whens: Vec<WhenClause>, otherwise: Option<Box<Stmt>> },
    /// `activate x ...` or `reactivate x ...`, for SIMULATION's processes.
    Activate { reactivate: bool, obj: Expr, how: Activation },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    IntDiv,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    RefEq,
    RefNe,
    And,
    Or,
    Imp,
    Eqv,
    AndThen,
    OrElse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i64),
    Real(f64),
    Char(u8),
    Text(Vec<u8>),
    Bool(bool),
    None,
    Notext,
    Name(Ident),
    /// `f(args)` or `x.f(args)`; also array indexing, told apart in checking.
    Call { callee: Box<Expr>, args: Vec<Expr> },
    Dot { obj: Box<Expr>, attr: Ident },
    Qua { obj: Box<Expr>, class: Ident },
    This(Ident),
    New { class: Ident, args: Vec<Expr> },
    Is { obj: Box<Expr>, class: Ident },
    In { obj: Box<Expr>, class: Ident },
    Unary { op: UnOp, expr: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    If { cond: Box<Expr>, then: Box<Expr>, els: Box<Expr> },
    /// `(e)`, kept because a parenthesised text variable is a value (3.7).
    Paren(Box<Expr>),
}
