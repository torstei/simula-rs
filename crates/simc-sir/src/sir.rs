//! The intermediate form: functions with typed locals and basic blocks,
//! shaped like libgccjit's model so that each backend is a one-to-one
//! translation.  Everything implicit in Simula is explicit here: frames,
//! static links, constructors, the prefix chain and runtime calls.

pub type StructId = usize;
pub type FuncId = usize;
pub type LocalId = usize;
pub type BlockId = usize;
pub type ClassIdx = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Int,
    Real,
    Bool,
    Char,
    Text,
    /// A pointer to a frame or class struct.
    Ptr(StructId),
    /// A frame struct itself, as the storage of a block's stack frame.
    Frame(StructId),
    /// `sim_object *`, any object.
    Object,
    /// `sim_array *`.
    Array,
    /// `sim_label`: a frame and the index of a label in it.
    Label,
    /// `sim_unwind`: the record of an unwind point, a local only.
    Unwind,
    /// `sim_name`: a thunk and its environment, for a name parameter.
    Name,
    /// `void *`, the environment of a thunk.
    Opaque,
    /// `sim_closure`: a procedure and its environment, for a procedure
    /// parameter.
    Closure,
    Void,
}

#[derive(Debug)]
pub struct Module {
    /// A C identifier, used as the prefix of every generated global name.
    pub name: String,
    /// The source file, for line directives.
    pub source: String,
    pub structs: Vec<StructDef>,
    pub classes: Vec<ClassLayout>,
    pub functions: Vec<Function>,
    pub texts: Vec<Vec<u8>>,
    /// The main block's function; none when a module is compiled.
    pub main: Option<FuncId>,
    /// C functions called through external C procedures.
    pub c_functions: Vec<CFunction>,
    /// Functions C programs call: the module's exports.
    pub exports: Vec<ExportFn>,
    /// What the module describes of its top level for run-time lookup; empty
    /// unless it is a module.
    pub describe: Describe,
}

/// The classes and procedures at a module's top level, as the run time
/// describes them to C: names, types, and how to call and reach them.
#[derive(Debug, Default)]
pub struct Describe {
    pub procs: Vec<DescProc>,
    pub classes: Vec<DescClass>,
}

#[derive(Debug, Clone)]
pub struct DescClass {
    pub class: ClassIdx,
    pub ctor: DescProc,
    pub methods: Vec<DescProc>,
    pub attrs: Vec<DescAttr>,
}

/// A procedure, constructor or method.
#[derive(Debug, Clone)]
pub struct DescProc {
    /// `new` for a constructor.
    pub name: String,
    pub flags: u32,
    /// A method's object is not among the parameters.
    pub sig: DescSig,
    pub call: DescCall,
}

#[derive(Debug, Clone)]
pub enum DescCall {
    /// A top-level procedure.
    Proc(FuncId),
    Ctor(FuncId),
    /// A procedure attribute of a class, called with the object.
    Method(FuncId),
    /// A virtual procedure, bound by the object's class, with the types of
    /// its parameters as the compiled procedures take them.
    Virtual { slot: u32, params: Vec<Ty>, result: Ty },
}

#[derive(Debug, Clone)]
pub struct DescSig {
    pub params: Vec<DescParam>,
    pub result: DescTy,
}

#[derive(Debug, Clone)]
pub struct DescParam {
    pub name: String,
    pub ty: DescTy,
    pub mode: DescMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescMode {
    Value,
    Reference,
    Name,
}

/// A variable attribute of a class, at a field of its struct.
#[derive(Debug, Clone)]
pub struct DescAttr {
    pub name: String,
    pub flags: u32,
    pub ty: DescTy,
    pub st: StructId,
    pub field: usize,
}

/// A Simula type as the run time describes it.
#[derive(Debug, Clone)]
pub enum DescTy {
    Void,
    Int,
    Real,
    Bool,
    Char,
    Text,
    /// `None` for the type of `none`.
    Ref(Option<ClassIdx>),
    /// Zero dimensions where the declaration does not say.
    Array { elem: Box<DescTy>, dims: u8 },
    Label,
    Procedure(Box<DescSig>),
}

/// Flags of what a description says about an attribute: those of
/// `sim_xproc` and `sim_xattr` in the run time.
pub const DESC_HIDDEN: u32 = 1;
pub const DESC_PROTECTED: u32 = 2;

/// A C function standing for an exported procedure, constructor or
/// procedure attribute, converting between C's values and Simula's.
#[derive(Debug, Clone)]
pub struct ExportFn {
    pub name: String,
    pub call: ExportCall,
    /// Parameters as C passes them; a procedure attribute's object first.
    pub params: Vec<(String, ExportTy)>,
    pub result: ExportTy,
}

#[derive(Debug, Clone)]
pub enum ExportCall {
    /// A procedure at the module's top level, without environment.
    Proc(FuncId),
    /// A class's constructor, giving a handle to the new object.
    New(FuncId),
    /// A procedure attribute, called with the object, of struct `st`.
    Method { f: FuncId, st: StructId },
    /// A virtual procedure, bound by the object's class.
    Virtual { slot: u32, params: Vec<Ty>, result: Ty },
}

/// A value as C passes it: `long`, `double`, `bool`, `char`, a C string for
/// a text, a `sim_handle` for an object of the struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportTy {
    Void,
    Long,
    Double,
    Bool,
    Char,
    Text,
    Handle(StructId),
}

/// A C function an external C procedure stands for, with the C types cim's
/// conventions give its parameters and result.
#[derive(Debug, Clone, PartialEq)]
pub struct CFunction {
    pub name: String,
    pub result: CType,
    pub params: Vec<CType>,
}

/// The C types of values passed to and from C: integers as `long`, reals
/// as `double`, characters and booleans as `char`, and pointers to them;
/// texts reach C as `char *`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CType {
    Void,
    Long,
    Double,
    Char,
    Ptr(CBase),
    /// A procedure C may call back through cim-callback.h: `sim_closure`,
    /// laid out as cim's `cim_proc`.
    Closure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CBase {
    Long,
    Double,
    Char,
}

/// Where a function or class descriptor is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linkage {
    /// Here, used only here.
    Local,
    /// Here, for other modules and programs to use.
    Export,
    /// In an imported module; only declared here.
    Import,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    /// The object header, `sim_object`, first in a class without prefix.
    Header,
    /// The prefix class's struct, embedded first.
    Prefix(StructId),
    /// A static link: the frame or object the declaration is nested in.
    Outer(Option<StructId>),
    /// The quasi-parallel system a block declaring classes heads, a
    /// `void *` the runtime makes on first use.
    System,
    Value(Ty),
}

#[derive(Debug)]
pub struct StructDef {
    /// The struct tag in C.
    pub name: String,
    pub class: Option<ClassIdx>,
    pub fields: Vec<(String, FieldKind)>,
}

#[derive(Debug)]
pub struct ClassLayout {
    /// The Simula name, for run-time messages.
    pub name: String,
    /// The global C name of the class descriptor.
    pub desc: String,
    pub st: StructId,
    pub prefix: Option<ClassIdx>,
    pub depth: u32,
    /// The body function of this level; the prefixes' come from their own
    /// layouts.
    pub body: FuncId,
    pub ctor: FuncId,
    /// The procedure bound to each virtual slot, if any.
    pub vtable: Vec<Option<FuncId>>,
    pub may_detach: bool,
    /// A prefixed block, whose object heads a quasi-parallel system.
    pub block: bool,
    pub linkage: Linkage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuncKind {
    Proc,
    ClassBody { class: ClassIdx, level: u32 },
    Ctor(ClassIdx),
    Main,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameMode {
    /// Locals live in C locals only.
    None,
    /// A frame struct in a C local, passed by address to nested procedures.
    Stack(StructId),
    /// A frame struct on the heap, since objects may keep it alive.
    Heap(StructId),
}

#[derive(Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub kind: FuncKind,
    /// The static link parameter, typed as the enclosing frame or object.
    pub env: Option<Ty>,
    pub params: Vec<(String, Ty)>,
    pub result: Ty,
    pub locals: Vec<Local>,
    pub frame: FrameMode,
    /// The local holding the pointer to this function's own frame or object.
    pub self_local: Option<LocalId>,
    pub blocks: Vec<Block>,
    pub line: u32,
    /// Whether the function contains an unwind point, so that its locals
    /// must survive a `longjmp` back into it.
    pub unwind: bool,
    pub linkage: Linkage,
}

#[derive(Debug, Default)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub term: Option<Term>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Line(u32),
    Assign(Place, Value),
    Eval(Value),
}

#[derive(Debug, Clone)]
pub enum Place {
    Local(LocalId),
    Param(usize),
    Env,
    /// A field of the struct `st` reached through `base`.
    Field { base: Box<Value>, st: StructId, field: usize },
    /// The static link in the header of the object `base`, typed as a
    /// pointer to the frame or object `outer` the class is declared in.
    /// Every level of a prefix chain is declared in the same block, so one
    /// link serves them all.
    ObjOuter { base: Box<Value>, outer: Option<StructId> },
    /// An element of type `ty` of the array `arr`, bounds checked.
    Elem { arr: Box<Value>, index: Vec<Value>, ty: Ty },
    /// The storage of type `ty` that the pointer `ptr` points to.
    Deref { ptr: Box<Value>, ty: Ty },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone)]
pub enum Value {
    Int(i64),
    Real(f64),
    Bool(bool),
    Char(u8),
    /// A text constant from the module's pool.
    Text(usize),
    Notext,
    Null,
    Use(Place),
    AddrOf(Place),
    Unop(UnOp, Box<Value>),
    Binop(BinOp, Box<Value>, Box<Value>),
    /// A C conversion: integer to real, or between pointer types.
    Cast(Ty, Box<Value>),
    Call { f: FuncId, env: Option<Box<Value>>, args: Vec<Value> },
    /// A call through slot `slot` of the class descriptor of `obj`, which
    /// is also the environment.  `obj` must be stable, since it is used
    /// twice.  The bound procedures take `sim_object *` as environment.
    CallVirtual { obj: Box<Value>, slot: u32, params: Vec<Ty>, result: Ty, args: Vec<Value> },
    Runtime { name: &'static str, args: Vec<Value> },
    /// The address of a class descriptor.
    ClassDesc(ClassIdx),
    /// A zeroed frame struct on the heap.
    NewFrame(StructId),
    /// The size in bytes of a value of the type.
    SizeOf(Ty),
    /// A temporary array of integers, passed by address.
    IntList(Vec<Value>),
    Cond(Box<Value>, Box<Value>, Box<Value>),
    /// A name parameter's value: the thunk `f` with environment `env`.
    MakeName { f: FuncId, env: Box<Value> },
    /// A call of the thunk in `name`, a stable value of type `Name`, for a
    /// value of type `ty`: `op` 0 gets it, 1 assigns `arg` (by reference
    /// for a text), 2 assigns a text value, 3 locates the actual parameter
    /// in `*loc`, so that a later assignment with the same `loc` stores
    /// there without evaluating the actual again.  `loc`, a `void **`, is
    /// null for assignments not located beforehand.
    CallName { name: Box<Value>, ty: Ty, op: i64, arg: Box<Value>, loc: Box<Value> },
    /// A procedure parameter's value: the function `f`, whose first
    /// parameter is the environment, with `env`.
    MakeClosure { f: FuncId, env: Box<Value> },
    /// The procedure bound to a virtual slot of the object `obj`, a stable
    /// value, with the object as environment.
    VirtualClosure { obj: Box<Value>, slot: u32 },
    /// A call of the C function `c_functions[f]`.
    CallC { f: usize, args: Vec<Value> },
    /// A call through the closure `closure`, a stable value.
    CallClosure { closure: Box<Value>, params: Vec<Ty>, result: Ty, args: Vec<Value> },
    /// A label value: the frame or object of the label's block and the
    /// label's index among the unwind targets of that block.
    Label { frame: Box<Value>, index: u32 },
}

#[derive(Debug, Clone)]
pub enum Term {
    Jump(BlockId),
    Branch(Value, BlockId, BlockId),
    Switch(Value, Vec<BlockId>),
    Return(Option<Value>),
    /// `setjmp` on the unwind record in the local: `normal` on the way in,
    /// `resume` when a jump unwinds back to it.
    Setjmp { buf: LocalId, normal: BlockId, resume: BlockId },
    /// After a call that does not return.
    Unreachable,
}

impl Value {
    pub fn use_local(l: LocalId) -> Value {
        Value::Use(Place::Local(l))
    }

    /// Whether the value is a constant or a temporary nothing else writes,
    /// so it may be evaluated later without changing the result.
    pub fn is_stable(&self) -> bool {
        matches!(
            self,
            Value::Int(_)
                | Value::Real(_)
                | Value::Bool(_)
                | Value::Char(_)
                | Value::Text(_)
                | Value::Notext
                | Value::Null
                | Value::ClassDesc(_)
        )
    }
}
