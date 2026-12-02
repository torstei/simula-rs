//! Native code generation from SIR through libgccjit, into an object file:
//! the same structs, functions and descriptors the C backend writes as text.
//!
//! libgccjit does no implicit conversions, so values are converted here as
//! C would convert them; it has no conditional expression, compound literal
//! or `offsetof`, so conditional values become blocks, struct values
//! temporaries, and the collector's reference offsets are computed from the
//! struct layouts, which follow the C ABI.

mod ffi;

use ffi::*;
use simc_sir::*;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::c_int;
use std::path::Path;
use std::ptr::null_mut;

/// The C types of the runtime's interface, as simrt.h declares them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtTy {
    Void,
    Bool,
    CInt,
    U32,
    SizeT,
    Int,
    Real,
    Char,
    Text,
    Label,
    Closure,
    Name,
    TextPtr,
    VoidPtr,
    FnPtr,
}

include!(concat!(env!("OUT_DIR"), "/signatures.rs"));

/// The C library's functions generated code calls besides the runtime's.
const LIBM: &[(&str, RtTy, &[RtTy], bool)] = &[
    ("fabs", RtTy::Real, &[RtTy::Real], false),
    ("sin", RtTy::Real, &[RtTy::Real], false),
    ("cos", RtTy::Real, &[RtTy::Real], false),
    ("tan", RtTy::Real, &[RtTy::Real], false),
    ("atan", RtTy::Real, &[RtTy::Real], false),
    ("exp", RtTy::Real, &[RtTy::Real], false),
    ("sinh", RtTy::Real, &[RtTy::Real], false),
    ("cosh", RtTy::Real, &[RtTy::Real], false),
    ("tanh", RtTy::Real, &[RtTy::Real], false),
    ("fmax", RtTy::Real, &[RtTy::Real, RtTy::Real], false),
    ("fmin", RtTy::Real, &[RtTy::Real, RtTy::Real], false),
];

/// The runtime's struct sizes, alignments and offsets, from the C compiler.
/// Some are only checked, by the tests.
#[allow(dead_code)]
mod probe {
    include!(concat!(env!("OUT_DIR"), "/probe.rs"));
}

pub struct Options {
    pub opt_level: u32,
    pub debug: bool,
    /// Make the module register its description with the runtime when its
    /// object is loaded.
    pub register: bool,
}

/// Compiles the module to an object file.
pub fn compile(m: &Module, opts: &Options, object: &Path) -> Result<(), String> {
    unsafe {
        let ctx = gcc_jit_context_acquire();
        if ctx.is_null() {
            return Err("cannot start libgccjit".into());
        }
        gcc_jit_context_set_str_option(ctx, STR_OPTION_PROGNAME, cs("simc").as_ptr());
        gcc_jit_context_set_int_option(ctx, INT_OPTION_OPTIMIZATION_LEVEL, opts.opt_level.min(3) as c_int);
        gcc_jit_context_set_bool_option(ctx, BOOL_OPTION_DEBUGINFO, opts.debug as c_int);
        gcc_jit_context_set_bool_allow_unreachable_blocks(ctx, 1);
        // Objects link into position-independent executables.
        gcc_jit_context_add_command_line_option(ctx, cs("-fPIC").as_ptr());
        // A section for each function and datum, so that the linker drops
        // what nothing reaches: the descriptions of modules no host adds.
        gcc_jit_context_add_command_line_option(ctx, cs("-ffunction-sections").as_ptr());
        gcc_jit_context_add_command_line_option(ctx, cs("-fdata-sections").as_ptr());
        let mut g = Gen::new(ctx, m);
        g.register = opts.register;
        g.module();
        let path = cs(&object.to_string_lossy());
        let mut result = g.error();
        if result.is_ok() {
            gcc_jit_context_compile_to_file(ctx, OUTPUT_KIND_OBJECT_FILE, path.as_ptr());
            result = g.error();
        }
        gcc_jit_context_release(ctx);
        result
    }
}

fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

/// What a value is, for C's conversions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum K {
    Void,
    Bool,
    CInt,
    CChar,
    U32,
    SizeT,
    Int,
    Real,
    Char,
    /// Any pointer.
    Ptr,
    /// A struct value.
    Agg,
}

impl K {
    fn numeric(self) -> bool {
        matches!(self, K::Bool | K::CInt | K::CChar | K::U32 | K::SizeT | K::Int | K::Real | K::Char)
    }
}

/// A value and its type.
#[derive(Clone, Copy)]
struct V {
    rv: *mut gcc_jit_rvalue,
    t: *mut gcc_jit_type,
    k: K,
}

/// A place and its type.
#[derive(Clone, Copy)]
struct L {
    lv: *mut gcc_jit_lvalue,
    t: *mut gcc_jit_type,
    k: K,
    /// Whether the place is volatile, so reading it or taking its address
    /// gives a qualified type that must be converted back.
    volatile: bool,
}

/// A struct's layout under the C ABI: size, alignment and each field's
/// offset.
#[derive(Clone)]
struct Layout {
    size: u64,
    align: u64,
    offsets: Vec<u64>,
}

fn layout(fields: &[(u64, u64)]) -> Layout {
    let mut off: u64 = 0;
    let mut align: u64 = 1;
    let mut offsets = Vec::new();
    for &(size, a) in fields {
        off = off.div_ceil(a) * a;
        offsets.push(off);
        off += size;
        align = align.max(a);
    }
    Layout { size: off.div_ceil(align) * align, align, offsets }
}

/// A runtime struct: its type and fields by name.
struct RtStruct {
    t: *mut gcc_jit_type,
    fields: Vec<*mut gcc_jit_field>,
}

/// The struct types of the description tables, as simrt's sim-lookup.h
/// declares them.
struct Xs {
    ty: RtStruct,
    param: RtStruct,
    proc: RtStruct,
    attr: RtStruct,
    class: RtStruct,
    module: RtStruct,
}

struct Types {
    void: *mut gcc_jit_type,
    bool_: *mut gcc_jit_type,
    cint: *mut gcc_jit_type,
    cchar: *mut gcc_jit_type,
    u8_: *mut gcc_jit_type,
    u32_: *mut gcc_jit_type,
    i64_: *mut gcc_jit_type,
    f64_: *mut gcc_jit_type,
    size_t: *mut gcc_jit_type,
    void_ptr: *mut gcc_jit_type,
    const_char_ptr: *mut gcc_jit_type,
    u8_ptr: *mut gcc_jit_type,
    fn_ptr: *mut gcc_jit_type,
    /// sim_object: cls, state, gc_bits, outer, comp.
    object: RtStruct,
    object_ptr: *mut gcc_jit_type,
    /// sim_textobj: size, konst, chars.
    textobj: RtStruct,
    /// sim_text: obj, start, length, off.
    text: RtStruct,
    text_ptr: *mut gcc_jit_type,
    /// sim_label: frame, index.
    label: RtStruct,
    /// sim_name and sim_closure: fn, env.
    name: RtStruct,
    closure: RtStruct,
    /// sim_unwind, as bytes: only the runtime and setjmp look inside.
    unwind: *mut gcc_jit_type,
    /// sim_class: name, prefix, depth, chain, size, ref_offsets, vtable,
    /// bodies, may_detach, block.
    class: RtStruct,
}

struct Gen<'a> {
    ctx: *mut gcc_jit_context,
    m: &'a Module,
    ty: Types,
    structs: Vec<*mut gcc_jit_type>,
    struct_handles: Vec<*mut gcc_jit_struct>,
    fields: Vec<Vec<*mut gcc_jit_field>>,
    layouts: Vec<Option<Layout>>,
    funcs: Vec<*mut gcc_jit_function>,
    c_funcs: Vec<*mut gcc_jit_function>,
    runtime: HashMap<&'static str, (*mut gcc_jit_function, RtTy, Vec<RtTy>)>,
    class_descs: Vec<*mut gcc_jit_lvalue>,
    frame_refs: Vec<*mut gcc_jit_lvalue>,
    texts: Vec<*mut gcc_jit_lvalue>,
    notext: *mut gcc_jit_lvalue,
    /// `sim_pos`, and the fields of its `struct sim_pos`.
    sim_pos: *mut gcc_jit_lvalue,
    pos_t: *mut gcc_jit_type,
    pos_source: *mut gcc_jit_field,
    pos_line: *mut gcc_jit_field,
    setjmp: *mut gcc_jit_function,
    memset: *mut gcc_jit_function,
    unreachable: *mut gcc_jit_function,
    source: CString,
    register: bool,
}

impl<'a> Gen<'a> {
    unsafe fn new(ctx: *mut gcc_jit_context, m: &'a Module) -> Gen<'a> {
        let t = |k| gcc_jit_context_get_type(ctx, k);
        let void = t(TYPE_VOID);
        let void_ptr = t(TYPE_VOID_PTR);
        let u32_ = t(TYPE_UINT32_T);
        let u8_ = t(TYPE_UINT8_T);
        let bool_ = t(TYPE_BOOL);
        let cint = t(TYPE_INT);
        let mk = |name: &str, fields: &[(&str, *mut gcc_jit_type)]| -> RtStruct {
            let mut fs: Vec<*mut gcc_jit_field> =
                fields.iter().map(|(n, ft)| gcc_jit_context_new_field(ctx, null_mut(), *ft, cs(n).as_ptr())).collect();
            let s = gcc_jit_context_new_struct_type(ctx, null_mut(), cs(name).as_ptr(), fs.len() as c_int, fs.as_mut_ptr());
            RtStruct { t: gcc_jit_struct_as_type(s), fields: fs }
        };
        let fn_ptr = gcc_jit_context_new_function_ptr_type(ctx, null_mut(), void, 0, null_mut(), 0);
        let object = mk(
            "sim_object",
            &[("cls", void_ptr), ("state", u32_), ("gc_bits", u32_), ("outer", void_ptr), ("comp", void_ptr)],
        );
        let object_ptr = gcc_jit_type_get_pointer(object.t);
        let u8_ptr = gcc_jit_type_get_pointer(u8_);
        let textobj = mk("sim_textobj", &[("size", u32_), ("konst", bool_), ("chars", u8_ptr)]);
        let text = mk(
            "sim_text",
            &[("obj", gcc_jit_type_get_pointer(textobj.t)), ("start", u32_), ("length", u32_), ("off", u32_)],
        );
        let text_ptr = gcc_jit_type_get_pointer(text.t);
        let label = mk("sim_label", &[("frame", void_ptr), ("index", cint)]);
        let name = mk("sim_name", &[("fn", fn_ptr), ("env", void_ptr)]);
        let closure = mk("sim_closure", &[("fn", fn_ptr), ("env", void_ptr)]);
        let bytes = gcc_jit_context_new_array_type(ctx, null_mut(), u8_, probe::UNWIND_SIZE as c_int);
        let mut uf = [gcc_jit_context_new_field(ctx, null_mut(), bytes, cs("bytes").as_ptr())];
        let us = gcc_jit_context_new_struct_type(ctx, null_mut(), cs("sim_unwind").as_ptr(), 1, uf.as_mut_ptr());
        let unwind = gcc_jit_type_get_aligned(gcc_jit_struct_as_type(us), probe::UNWIND_ALIGN as usize);
        let class = mk(
            "sim_class",
            &[
                ("name", t(TYPE_CONST_CHAR_PTR)),
                ("prefix", void_ptr),
                ("depth", u32_),
                ("chain", void_ptr),
                ("size", u32_),
                ("ref_offsets", void_ptr),
                ("vtable", void_ptr),
                ("bodies", void_ptr),
                ("may_detach", bool_),
                ("block", bool_),
            ],
        );
        let ty = Types {
            void,
            bool_,
            cint,
            cchar: t(TYPE_CHAR),
            u8_,
            u32_,
            i64_: t(TYPE_INT64_T),
            f64_: t(TYPE_DOUBLE),
            size_t: t(TYPE_SIZE_T),
            void_ptr,
            const_char_ptr: t(TYPE_CONST_CHAR_PTR),
            u8_ptr,
            fn_ptr,
            object,
            object_ptr,
            textobj,
            text,
            text_ptr,
            label,
            name,
            closure,
            unwind,
            class,
        };
        let pos = mk("sim_pos", &[("source", t(TYPE_CONST_CHAR_PTR)), ("line", u32_)]);
        let sim_pos = gcc_jit_context_new_global(ctx, null_mut(), GLOBAL_IMPORTED, pos.t, cs("sim_pos").as_ptr());
        // The runtime's sim_pos is thread-local.
        gcc_jit_lvalue_set_tls_model(sim_pos, TLS_MODEL_GLOBAL_DYNAMIC);
        let mut jp = [gcc_jit_context_new_param(ctx, null_mut(), void_ptr, cs("env").as_ptr())];
        let setjmp =
            gcc_jit_context_new_function(ctx, null_mut(), FUNCTION_IMPORTED, cint, cs("_setjmp").as_ptr(), 1, jp.as_mut_ptr(), 0);
        gcc_jit_function_add_attribute(setjmp, FN_ATTRIBUTE_RETURNS_TWICE);
        Gen {
            ctx,
            m,
            ty,
            structs: Vec::new(),
            struct_handles: Vec::new(),
            fields: Vec::new(),
            layouts: vec![None; m.structs.len()],
            funcs: Vec::new(),
            c_funcs: Vec::new(),
            runtime: HashMap::new(),
            class_descs: Vec::new(),
            frame_refs: Vec::new(),
            texts: Vec::new(),
            notext: null_mut(),
            sim_pos,
            pos_t: pos.t,
            pos_source: pos.fields[0],
            pos_line: pos.fields[1],
            setjmp,
            memset: gcc_jit_context_get_builtin_function(ctx, cs("__builtin_memset").as_ptr()),
            unreachable: gcc_jit_context_get_builtin_function(ctx, cs("__builtin_unreachable").as_ptr()),
            source: cs(&m.source),
            register: false,
        }
    }

    unsafe fn error(&self) -> Result<(), String> {
        let e = gcc_jit_context_get_first_error(self.ctx);
        if e.is_null() {
            Ok(())
        } else {
            Err(format!("libgccjit: {}", CStr::from_ptr(e).to_string_lossy()))
        }
    }

    // ---- Types ---------------------------------------------------------

    fn ty(&self, t: Ty) -> (*mut gcc_jit_type, K) {
        let ty = &self.ty;
        match t {
            Ty::Int => (ty.i64_, K::Int),
            Ty::Real => (ty.f64_, K::Real),
            Ty::Bool => (ty.bool_, K::Bool),
            Ty::Char => (ty.u8_, K::Char),
            Ty::Text => (ty.text.t, K::Agg),
            Ty::Ptr(st) => (unsafe { gcc_jit_type_get_pointer(self.structs[st]) }, K::Ptr),
            Ty::Frame(st) => (self.structs[st], K::Agg),
            Ty::Object => (ty.object_ptr, K::Ptr),
            Ty::Array | Ty::Opaque => (ty.void_ptr, K::Ptr),
            Ty::Label => (ty.label.t, K::Agg),
            Ty::Unwind => (ty.unwind, K::Agg),
            Ty::Name => (ty.name.t, K::Agg),
            Ty::Closure => (ty.closure.t, K::Agg),
            Ty::Void => (ty.void, K::Void),
        }
    }

    fn rt_ty(&self, t: RtTy) -> (*mut gcc_jit_type, K) {
        let ty = &self.ty;
        match t {
            RtTy::Void => (ty.void, K::Void),
            RtTy::Bool => (ty.bool_, K::Bool),
            RtTy::CInt => (ty.cint, K::CInt),
            RtTy::U32 => (ty.u32_, K::U32),
            RtTy::SizeT => (ty.size_t, K::SizeT),
            RtTy::Int => (ty.i64_, K::Int),
            RtTy::Real => (ty.f64_, K::Real),
            RtTy::Char => (ty.u8_, K::Char),
            RtTy::Text => (ty.text.t, K::Agg),
            RtTy::Label => (ty.label.t, K::Agg),
            RtTy::Closure => (ty.closure.t, K::Agg),
            RtTy::Name => (ty.name.t, K::Agg),
            RtTy::TextPtr => (ty.text_ptr, K::Ptr),
            RtTy::VoidPtr => (ty.void_ptr, K::Ptr),
            RtTy::FnPtr => (ty.fn_ptr, K::Ptr),
        }
    }

    fn c_ty(&self, t: CType) -> (*mut gcc_jit_type, K) {
        match t {
            CType::Void => (self.ty.void, K::Void),
            CType::Long => (self.ty.i64_, K::Int),
            CType::Double => (self.ty.f64_, K::Real),
            CType::Char => (self.ty.cchar, K::CChar),
            CType::Ptr(_) => (self.ty.void_ptr, K::Ptr),
            CType::Closure => (self.ty.closure.t, K::Agg),
        }
    }

    fn export_ty(&self, t: ExportTy) -> (*mut gcc_jit_type, K) {
        match t {
            ExportTy::Void => (self.ty.void, K::Void),
            ExportTy::Long => (self.ty.i64_, K::Int),
            ExportTy::Double => (self.ty.f64_, K::Real),
            ExportTy::Bool => (self.ty.bool_, K::Bool),
            ExportTy::Char => (self.ty.cchar, K::CChar),
            ExportTy::Text => (self.ty.const_char_ptr, K::Ptr),
            ExportTy::Handle(_) => (self.ty.void_ptr, K::Ptr),
        }
    }

    fn ty_layout(&mut self, t: Ty) -> (u64, u64) {
        match t {
            Ty::Int | Ty::Real | Ty::Ptr(_) | Ty::Object | Ty::Array | Ty::Opaque => (8, 8),
            Ty::Bool | Ty::Char => (1, 1),
            Ty::Text => (probe::TEXT_SIZE, probe::TEXT_ALIGN),
            Ty::Label => (probe::LABEL_SIZE, probe::LABEL_ALIGN),
            Ty::Unwind => (probe::UNWIND_SIZE, probe::UNWIND_ALIGN),
            Ty::Name => (probe::NAME_SIZE, probe::NAME_ALIGN),
            Ty::Closure => (probe::CLOSURE_SIZE, probe::CLOSURE_ALIGN),
            Ty::Frame(st) => {
                let l = self.struct_layout(st);
                (l.size, l.align)
            }
            Ty::Void => (0, 1),
        }
    }

    fn struct_layout(&mut self, st: StructId) -> Layout {
        if let Some(l) = &self.layouts[st] {
            return l.clone();
        }
        let kinds: Vec<FieldKind> = self.m.structs[st].fields.iter().map(|(_, k)| k.clone()).collect();
        let fields: Vec<(u64, u64)> = kinds
            .iter()
            .map(|k| match k {
                FieldKind::Header => (probe::OBJECT_SIZE, probe::OBJECT_ALIGN),
                FieldKind::Prefix(p) => {
                    let l = self.struct_layout(*p);
                    (l.size, l.align)
                }
                FieldKind::Outer(_) | FieldKind::System => (8, 8),
                FieldKind::Value(t) => self.ty_layout(*t),
            })
            .collect();
        let l = layout(&fields);
        self.layouts[st] = Some(l.clone());
        l
    }

    /// The offsets of every reference in a struct, for the collector: object
    /// pointers, static links, and the references inside texts, labels,
    /// names and closures.
    fn ref_offsets(&mut self, st: StructId, base: u64, out: &mut Vec<u32>) {
        let l = self.struct_layout(st);
        let kinds: Vec<FieldKind> = self.m.structs[st].fields.iter().map(|(_, k)| k.clone()).collect();
        for (i, k) in kinds.iter().enumerate() {
            let off = base + l.offsets[i];
            match k {
                FieldKind::Prefix(p) => self.ref_offsets(*p, off, out),
                FieldKind::Outer(_) | FieldKind::System | FieldKind::Value(Ty::Ptr(_) | Ty::Object | Ty::Array) => out.push(off as u32),
                FieldKind::Value(Ty::Text) => out.push((off + probe::TEXT_OBJ) as u32),
                FieldKind::Value(Ty::Label) => out.push((off + probe::LABEL_FRAME) as u32),
                FieldKind::Value(Ty::Name) => out.push((off + probe::NAME_ENV) as u32),
                FieldKind::Value(Ty::Closure) => out.push((off + probe::CLOSURE_ENV) as u32),
                _ => {}
            }
        }
    }

    // ---- Constants -----------------------------------------------------

    unsafe fn int(&self, t: *mut gcc_jit_type, i: i64) -> *mut gcc_jit_rvalue {
        gcc_jit_context_new_rvalue_from_long(self.ctx, t, i as _)
    }

    unsafe fn null(&self) -> *mut gcc_jit_rvalue {
        gcc_jit_context_null(self.ctx, self.ty.void_ptr)
    }

    unsafe fn cast(&self, rv: *mut gcc_jit_rvalue, t: *mut gcc_jit_type) -> *mut gcc_jit_rvalue {
        gcc_jit_context_new_cast(self.ctx, null_mut(), rv, t)
    }

    unsafe fn addr(&self, l: *mut gcc_jit_lvalue) -> *mut gcc_jit_rvalue {
        gcc_jit_lvalue_get_address(l, null_mut())
    }

    unsafe fn fn_addr(&self, f: *mut gcc_jit_function) -> *mut gcc_jit_rvalue {
        self.cast(gcc_jit_function_get_address(f, null_mut()), self.ty.fn_ptr)
    }

    unsafe fn global(&self, kind: c_int, t: *mut gcc_jit_type, name: &str) -> *mut gcc_jit_lvalue {
        gcc_jit_context_new_global(self.ctx, null_mut(), kind, t, cs(name).as_ptr())
    }

    unsafe fn bytes_global(&self, name: &str, elem: *mut gcc_jit_type, bytes: &[u8], count: usize) -> *mut gcc_jit_lvalue {
        let t = gcc_jit_context_new_array_type(self.ctx, null_mut(), elem, count.max(1) as c_int);
        let g = self.global(GLOBAL_INTERNAL, t, name);
        let mut data = bytes.to_vec();
        let elem_size = if elem == self.ty.u32_ { 4 } else { 1 };
        data.resize(count.max(1) * elem_size, 0);
        gcc_jit_global_set_initializer(g, data.as_ptr() as *const _, data.len());
        g
    }

    unsafe fn construct(&self, s: &RtStruct, values: &[*mut gcc_jit_rvalue]) -> *mut gcc_jit_rvalue {
        let mut fs = s.fields.clone();
        let mut vs = values.to_vec();
        gcc_jit_context_new_struct_constructor(self.ctx, null_mut(), s.t, vs.len(), fs.as_mut_ptr(), vs.as_mut_ptr())
    }

    // ---- The module ----------------------------------------------------

    unsafe fn module(&mut self) {
        let m = self.m;
        self.declare_structs();
        self.declare_functions();
        for (i, st) in m.structs.iter().enumerate() {
            if st.class.is_some() {
                self.frame_refs.push(null_mut());
                continue;
            }
            let mut refs = Vec::new();
            self.ref_offsets(i, 0, &mut refs);
            refs.push(u32::MAX);
            let bytes: Vec<u8> = refs.iter().flat_map(|r| r.to_ne_bytes()).collect();
            let g = self.bytes_global(&format!("{}_refs", st.name), self.ty.u32_, &bytes, refs.len());
            self.frame_refs.push(g);
        }
        self.texts();
        self.declare_descriptors();
        for (i, f) in m.functions.iter().enumerate() {
            if f.linkage != Linkage::Import {
                FnGen::new(self, i).emit();
            }
        }
        self.define_descriptors();
        self.describe();
        self.exports();
        if let Some(main) = m.main {
            self.main(main);
        }
    }

    unsafe fn declare_structs(&mut self) {
        let m = self.m;
        for s in &m.structs {
            let st = gcc_jit_context_new_opaque_struct(self.ctx, null_mut(), cs(&s.name).as_ptr());
            self.structs.push(gcc_jit_struct_as_type(st));
            self.struct_handles.push(st);
            self.fields.push(Vec::new());
        }
        // A class struct embeds its prefix's, so complete them in prefix
        // order, as the C backend defines them.
        let mut order: Vec<StructId> = (0..m.structs.len()).collect();
        order.sort_by_key(|&s| m.structs[s].class.map_or(u32::MAX, |c| m.classes[c].depth));
        for s in order {
            let mut fs = Vec::new();
            for (name, kind) in &m.structs[s].fields {
                let t = match kind {
                    FieldKind::Header => self.ty.object.t,
                    FieldKind::Prefix(p) => self.structs[*p],
                    FieldKind::Outer(Some(p)) => gcc_jit_type_get_pointer(self.structs[*p]),
                    FieldKind::Outer(None) | FieldKind::System => self.ty.void_ptr,
                    FieldKind::Value(t) => self.ty(*t).0,
                };
                fs.push(gcc_jit_context_new_field(self.ctx, null_mut(), t, cs(name).as_ptr()));
            }
            gcc_jit_struct_set_fields(self.struct_handles[s], null_mut(), fs.len() as c_int, fs.as_mut_ptr());
            self.fields[s] = fs;
        }
    }

    unsafe fn declare_functions(&mut self) {
        let m = self.m;
        for f in &m.functions {
            let mut params = Vec::new();
            if let Some(env) = f.env {
                params.push(gcc_jit_context_new_param(self.ctx, null_mut(), self.ty(env).0, cs("_env").as_ptr()));
            }
            for (n, t) in &f.params {
                params.push(gcc_jit_context_new_param(self.ctx, null_mut(), self.ty(*t).0, cs(n).as_ptr()));
            }
            let kind = match f.linkage {
                Linkage::Local => FUNCTION_INTERNAL,
                Linkage::Export => FUNCTION_EXPORTED,
                Linkage::Import => FUNCTION_IMPORTED,
            };
            let loc = gcc_jit_context_new_location(self.ctx, self.source.as_ptr(), f.line as c_int, 0);
            let func = gcc_jit_context_new_function(
                self.ctx,
                loc,
                kind,
                self.ty(f.result).0,
                cs(&f.name).as_ptr(),
                params.len() as c_int,
                params.as_mut_ptr(),
                0,
            );
            self.funcs.push(func);
        }
        for c in &m.c_functions {
            let mut params: Vec<*mut gcc_jit_param> = c
                .params
                .iter()
                .enumerate()
                .map(|(i, &t)| gcc_jit_context_new_param(self.ctx, null_mut(), self.c_ty(t).0, cs(&format!("a{}", i)).as_ptr()))
                .collect();
            let func = gcc_jit_context_new_function(
                self.ctx,
                null_mut(),
                FUNCTION_IMPORTED,
                self.c_ty(c.result).0,
                cs(&c.name).as_ptr(),
                params.len() as c_int,
                params.as_mut_ptr(),
                0,
            );
            self.c_funcs.push(func);
        }
    }

    /// A runtime function, declared on first use.
    unsafe fn runtime(&mut self, name: &'static str) -> (*mut gcc_jit_function, RtTy, Vec<RtTy>) {
        if let Some(r) = self.runtime.get(name) {
            return r.clone();
        }
        let (_, result, params, variadic) = SIGNATURES
            .iter()
            .chain(LIBM)
            .find(|(n, ..)| *n == name)
            .unwrap_or_else(|| panic!("the runtime does not declare {}", name));
        let mut ps: Vec<*mut gcc_jit_param> = params
            .iter()
            .enumerate()
            .map(|(i, &t)| gcc_jit_context_new_param(self.ctx, null_mut(), self.rt_ty(t).0, cs(&format!("a{}", i)).as_ptr()))
            .collect();
        let f = gcc_jit_context_new_function(
            self.ctx,
            null_mut(),
            FUNCTION_IMPORTED,
            self.rt_ty(*result).0,
            cs(name).as_ptr(),
            ps.len() as c_int,
            ps.as_mut_ptr(),
            *variadic as c_int,
        );
        let r = (f, *result, params.to_vec());
        self.runtime.insert(name, r.clone());
        r
    }

    /// Each text constant as a sim_text global: the characters, the text
    /// object, and a text value referring to all of it.
    unsafe fn texts(&mut self) {
        let m = self.m;
        for (i, t) in m.texts.iter().enumerate() {
            let chars = self.bytes_global(&format!("{}_chars_{}", m.name, i), self.ty.u8_, t, t.len());
            let obj = self.global(GLOBAL_INTERNAL, self.ty.textobj.t, &format!("{}_text_{}", m.name, i));
            let init = self.construct(
                &self.ty.textobj,
                &[
                    self.int(self.ty.u32_, t.len() as i64),
                    gcc_jit_context_new_rvalue_from_int(self.ctx, self.ty.bool_, 1),
                    self.cast(self.addr(chars), self.ty.u8_ptr),
                ],
            );
            gcc_jit_global_set_initializer_rvalue(obj, init);
            let val = self.global(GLOBAL_INTERNAL, self.ty.text.t, &format!("{}_textval_{}", m.name, i));
            let init = self.construct(
                &self.ty.text,
                &[
                    self.addr(obj),
                    self.int(self.ty.u32_, 0),
                    self.int(self.ty.u32_, t.len() as i64),
                    self.int(self.ty.u32_, 0),
                ],
            );
            gcc_jit_global_set_initializer_rvalue(val, init);
            self.texts.push(val);
        }
        let notext = self.global(GLOBAL_INTERNAL, self.ty.text.t, &format!("{}_notext", m.name));
        let init = self.construct(
            &self.ty.text,
            &[
                gcc_jit_context_null(self.ctx, gcc_jit_type_get_pointer(self.ty.textobj.t)),
                self.int(self.ty.u32_, 0),
                self.int(self.ty.u32_, 0),
                self.int(self.ty.u32_, 0),
            ],
        );
        gcc_jit_global_set_initializer_rvalue(notext, init);
        self.notext = notext;
    }

    unsafe fn declare_descriptors(&mut self) {
        for c in &self.m.classes {
            let kind = match c.linkage {
                Linkage::Local => GLOBAL_INTERNAL,
                Linkage::Export => GLOBAL_EXPORTED,
                Linkage::Import => GLOBAL_IMPORTED,
            };
            let g = self.global(kind, self.ty.class.t, &c.desc);
            self.class_descs.push(g);
        }
    }

    unsafe fn define_descriptors(&mut self) {
        let m = self.m;
        for (i, c) in m.classes.iter().enumerate() {
            if c.linkage == Linkage::Import {
                continue;
            }
            let mut chain = Vec::new();
            let mut k = Some(i);
            while let Some(x) = k {
                chain.push(x);
                k = m.classes[x].prefix;
            }
            chain.reverse();
            let suffix = &c.desc[c.desc.find("_class__").unwrap() + 8..];
            let ptr_array = |g: &Self, name: &str, elem: *mut gcc_jit_type, items: Vec<*mut gcc_jit_rvalue>| {
                let t = gcc_jit_context_new_array_type(g.ctx, null_mut(), elem, items.len() as c_int);
                let gl = g.global(GLOBAL_INTERNAL, t, name);
                let mut items = items;
                let init = gcc_jit_context_new_array_constructor(g.ctx, null_mut(), t, items.len(), items.as_mut_ptr());
                gcc_jit_global_set_initializer_rvalue(gl, init);
                g.cast(g.addr(gl), g.ty.void_ptr)
            };
            let items = chain.iter().map(|&x| self.cast(self.addr(self.class_descs[x]), self.ty.void_ptr)).collect();
            let chain_v = ptr_array(self, &format!("{}_chain__{}", m.name, suffix), self.ty.void_ptr, items);
            let items = chain.iter().map(|&x| self.fn_addr(self.funcs[m.classes[x].body])).collect();
            let bodies_v = ptr_array(self, &format!("{}_bodies__{}", m.name, suffix), self.ty.fn_ptr, items);
            let mut refs = Vec::new();
            self.ref_offsets(c.st, 0, &mut refs);
            refs.push(u32::MAX);
            let bytes: Vec<u8> = refs.iter().flat_map(|r| r.to_ne_bytes()).collect();
            let refs_g = self.bytes_global(&format!("{}_refs__{}", m.name, suffix), self.ty.u32_, &bytes, refs.len());
            let refs_v = self.cast(self.addr(refs_g), self.ty.void_ptr);
            let vtable_v = if c.vtable.is_empty() {
                self.null()
            } else {
                let items = c
                    .vtable
                    .iter()
                    .map(|f| match f {
                        Some(f) => self.fn_addr(self.funcs[*f]),
                        None => gcc_jit_context_null(self.ctx, self.ty.fn_ptr),
                    })
                    .collect();
                ptr_array(self, &format!("{}_vtable__{}", m.name, suffix), self.ty.fn_ptr, items)
            };
            let prefix = match c.prefix {
                Some(p) => self.cast(self.addr(self.class_descs[p]), self.ty.void_ptr),
                None => self.null(),
            };
            let size = self.struct_layout(c.st).size;
            let init = self.construct(
                &self.ty.class,
                &[
                    gcc_jit_context_new_string_literal(self.ctx, cs(&c.name).as_ptr()),
                    prefix,
                    self.int(self.ty.u32_, c.depth as i64),
                    chain_v,
                    self.int(self.ty.u32_, size as i64),
                    refs_v,
                    vtable_v,
                    bodies_v,
                    gcc_jit_context_new_rvalue_from_int(self.ctx, self.ty.bool_, c.may_detach as c_int),
                    gcc_jit_context_new_rvalue_from_int(self.ctx, self.ty.bool_, c.block as c_int),
                ],
            );
            gcc_jit_global_set_initializer_rvalue(self.class_descs[i], init);
        }
    }


    // ---- Descriptions for lookup by name ---------------------------------

    unsafe fn mk_struct(&self, name: &str, fields: &[(&str, *mut gcc_jit_type)]) -> RtStruct {
        let mut fs: Vec<*mut gcc_jit_field> =
            fields.iter().map(|(n, ft)| gcc_jit_context_new_field(self.ctx, null_mut(), *ft, cs(n).as_ptr())).collect();
        let s = gcc_jit_context_new_struct_type(self.ctx, null_mut(), cs(name).as_ptr(), fs.len() as c_int, fs.as_mut_ptr());
        RtStruct { t: gcc_jit_struct_as_type(s), fields: fs }
    }

    /// A constant array of `items`, as a pointer to its first element; null
    /// if there are none.
    unsafe fn const_array(&self, name: &str, elem: *mut gcc_jit_type, mut items: Vec<*mut gcc_jit_rvalue>) -> *mut gcc_jit_rvalue {
        if items.is_empty() {
            return self.null();
        }
        let t = gcc_jit_context_new_array_type(self.ctx, null_mut(), elem, items.len() as c_int);
        let g = self.global(GLOBAL_INTERNAL, t, name);
        let init = gcc_jit_context_new_array_constructor(self.ctx, null_mut(), t, items.len(), items.as_mut_ptr());
        gcc_jit_global_set_initializer_rvalue(g, init);
        self.cast(self.addr(g), self.ty.void_ptr)
    }

    unsafe fn str_lit(&self, s: &str) -> *mut gcc_jit_rvalue {
        gcc_jit_context_new_string_literal(self.ctx, cs(s).as_ptr())
    }

    /// A `sim_xtype`, with what it points to defined first.
    unsafe fn xtype(&mut self, x: &Xs, t: &DescTy, hint: &str) -> *mut gcc_jit_rvalue {
        let m = self.m;
        let (kind, dims, cls, elem, sig) = match t {
            DescTy::Void => (0, 0, self.null(), self.null(), self.null()),
            DescTy::Int => (1, 0, self.null(), self.null(), self.null()),
            DescTy::Real => (2, 0, self.null(), self.null(), self.null()),
            DescTy::Bool => (3, 0, self.null(), self.null(), self.null()),
            DescTy::Char => (4, 0, self.null(), self.null(), self.null()),
            DescTy::Text => (5, 0, self.null(), self.null(), self.null()),
            DescTy::Ref(None) => (6, 0, self.null(), self.null(), self.null()),
            DescTy::Ref(Some(c)) => (6, 0, self.cast(self.addr(self.class_descs[*c]), self.ty.void_ptr), self.null(), self.null()),
            DescTy::Array { elem, dims } => {
                let e = self.xtype(x, elem, &format!("{}e", hint));
                let g = self.global(GLOBAL_INTERNAL, x.ty.t, &format!("{}__{}e", m.name, hint));
                gcc_jit_global_set_initializer_rvalue(g, e);
                (7, *dims as i64, self.null(), self.cast(self.addr(g), self.ty.void_ptr), self.null())
            }
            DescTy::Label => (8, 0, self.null(), self.null(), self.null()),
            DescTy::Procedure(sig) => {
                let (params, n, result) = self.xsig(x, sig, &format!("{}s", hint));
                let g = self.global(GLOBAL_INTERNAL, x.proc.t, &format!("{}__{}s", m.name, hint));
                let init = self.construct(
                    &x.proc,
                    &[
                        self.str_lit(""),
                        self.int(self.ty.u32_, 0),
                        self.int(self.ty.u32_, n as i64),
                        params,
                        result,
                        self.null(),
                        gcc_jit_context_null(self.ctx, self.ty.fn_ptr),
                        self.int(self.ty.cint, -1),
                        gcc_jit_context_null(self.ctx, self.ty.fn_ptr),
                    ],
                );
                gcc_jit_global_set_initializer_rvalue(g, init);
                (9, 0, self.null(), self.null(), self.cast(self.addr(g), self.ty.void_ptr))
            }
        };
        self.construct(&x.ty, &[self.int(self.ty.u8_, kind), self.int(self.ty.u8_, dims), cls, elem, sig])
    }

    /// The parameter table, its length and the result type of a signature.
    unsafe fn xsig(&mut self, x: &Xs, sig: &DescSig, hint: &str) -> (*mut gcc_jit_rvalue, usize, *mut gcc_jit_rvalue) {
        let mut items = Vec::new();
        for (i, p) in sig.params.iter().enumerate() {
            let ty = self.xtype(x, &p.ty, &format!("{}p{}", hint, i));
            let mode = match p.mode {
                DescMode::Value => 0,
                DescMode::Reference => 1,
                DescMode::Name => 2,
            };
            items.push(self.construct(&x.param, &[self.str_lit(&p.name), ty, self.int(self.ty.u8_, mode)]));
        }
        let result = self.xtype(x, &sig.result, &format!("{}r", hint));
        let table = self.const_array(&format!("{}__{}ps", self.m.name, hint), x.param.t, items);
        (table, sig.params.len(), result)
    }

    /// The thunk for procedures taking `params` and giving `result`,
    /// defined once for all of that shape; none if the thunks do not pass a
    /// parameter or the result.
    unsafe fn thunk(&mut self, params: &[Ty], result: Ty, done: &mut HashMap<String, *mut gcc_jit_function>) -> Option<*mut gcc_jit_function> {
        let code = |t: Ty| match t {
            Ty::Int => Some('i'),
            Ty::Real => Some('r'),
            Ty::Bool => Some('b'),
            Ty::Char => Some('c'),
            Ty::Text => Some('t'),
            Ty::Ptr(_) | Ty::Object => Some('p'),
            Ty::Array => Some('a'),
            _ => None,
        };
        let mut key = String::new();
        for t in params {
            key.push(code(*t)?);
        }
        let rc = if result == Ty::Void { 'v' } else { code(result)? };
        let name = format!("{}__thunk_{}_{}", self.m.name, key, rc);
        if let Some(f) = done.get(&name) {
            return Some(*f);
        }
        let ty = &self.ty;
        let mut ps = [
            gcc_jit_context_new_param(self.ctx, null_mut(), ty.fn_ptr, cs("fn").as_ptr()),
            gcc_jit_context_new_param(self.ctx, null_mut(), ty.void_ptr, cs("self").as_ptr()),
            gcc_jit_context_new_param(self.ctx, null_mut(), ty.void_ptr, cs("a").as_ptr()),
            gcc_jit_context_new_param(self.ctx, null_mut(), ty.void_ptr, cs("r").as_ptr()),
        ];
        let func = gcc_jit_context_new_function(self.ctx, null_mut(), FUNCTION_INTERNAL, ty.void, cs(&name).as_ptr(), 4, ps.as_mut_ptr(), 0);
        done.insert(name, func);
        let (void_ptr, cint, u8_ptr) = (ty.void_ptr, ty.cint, ty.u8_ptr);
        let mut fx = FnGen::bare(self, func);
        let slot = |fx: &FnGen, base: *mut gcc_jit_param, k: usize, t: *mut gcc_jit_type| -> *mut gcc_jit_lvalue {
            // The k'th sim_callarg of the array, as a place of type t.
            let bytes = fx.g.cast(gcc_jit_param_as_rvalue(base), u8_ptr);
            let at = gcc_jit_context_new_array_access(fx.g.ctx, null_mut(), bytes, fx.g.int(cint, (k as u64 * probe::CALLARG_SIZE) as i64));
            let p = fx.g.cast(fx.g.addr(at), gcc_jit_type_get_pointer(t));
            gcc_jit_rvalue_dereference(p, null_mut())
        };
        let mut sig = vec![(void_ptr, K::Ptr)];
        let mut args = vec![V { rv: gcc_jit_param_as_rvalue(ps[1]), t: void_ptr, k: K::Ptr }];
        for (k, t) in params.iter().enumerate() {
            let (pt, pk) = if matches!(t, Ty::Ptr(_) | Ty::Object | Ty::Array) { (void_ptr, K::Ptr) } else { fx.g.ty(*t) };
            let lv = slot(&fx, ps[2], k, pt);
            sig.push((pt, pk));
            args.push(V { rv: gcc_jit_lvalue_as_rvalue(lv), t: pt, k: pk });
        }
        let callee = gcc_jit_param_as_rvalue(ps[0]);
        let call = fx.call_ptr(callee, &sig, if result == Ty::Void { Ty::Void } else if matches!(result, Ty::Ptr(_)) { Ty::Object } else { result }, args);
        if result == Ty::Void {
            gcc_jit_block_add_eval(fx.cur, null_mut(), call.rv);
        } else {
            let out = slot(&fx, ps[3], 0, call.t);
            fx.assign(out, call.rv);
        }
        gcc_jit_block_end_with_void_return(fx.cur, null_mut());
        Some(func)
    }

    /// A `sim_xproc`.
    unsafe fn xproc(
        &mut self,
        x: &Xs,
        p: &DescProc,
        owner: Option<ClassIdx>,
        hint: &str,
        done: &mut HashMap<String, *mut gcc_jit_function>,
    ) -> *mut gcc_jit_rvalue {
        let m = self.m;
        let (params, n, result) = self.xsig(x, &p.sig, hint);
        let null_fn = gcc_jit_context_null(self.ctx, self.ty.fn_ptr);
        let (fn_v, slot, tys, res) = match &p.call {
            DescCall::Proc(f) | DescCall::Ctor(f) | DescCall::Method(f) => {
                let func = &m.functions[*f];
                (self.fn_addr(self.funcs[*f]), -1i64, func.params.iter().map(|(_, t)| *t).collect::<Vec<_>>(), func.result)
            }
            DescCall::Virtual { slot, params, result } => (null_fn, *slot as i64, params.clone(), *result),
        };
        let thunk = match self.thunk(&tys, res, done) {
            Some(f) => self.fn_addr(f),
            None => null_fn,
        };
        let cls = match owner {
            Some(c) => self.cast(self.addr(self.class_descs[c]), self.ty.void_ptr),
            None => self.null(),
        };
        self.construct(
            &x.proc,
            &[
                self.str_lit(&p.name),
                self.int(self.ty.u32_, p.flags as i64),
                self.int(self.ty.u32_, n as i64),
                params,
                result,
                cls,
                fn_v,
                self.int(self.ty.cint, slot),
                thunk,
            ],
        )
    }

    /// The tables describing what the module declares at its top level, as
    /// the C backend writes them.
    unsafe fn describe(&mut self) {
        let m = self.m;
        let d = &m.describe;
        if d.procs.is_empty() && d.classes.is_empty() {
            return;
        }
        let ty = &self.ty;
        let (u8_, u32_, cint, vp, cp, fp) = (ty.u8_, ty.u32_, ty.cint, ty.void_ptr, ty.const_char_ptr, ty.fn_ptr);
        let xt = self.mk_struct("sim_xtype", &[("kind", u8_), ("dims", u8_), ("cls", vp), ("elem", vp), ("sig", vp)]);
        let param = self.mk_struct("sim_xparam", &[("name", cp), ("type", xt.t), ("mode", u8_)]);
        let proc = self.mk_struct(
            "sim_xproc",
            &[("name", cp), ("flags", u32_), ("nparams", u32_), ("params", vp), ("result", xt.t), ("cls", vp), ("fn", fp), ("slot", cint), ("thunk", fp)],
        );
        let attr = self.mk_struct("sim_xattr", &[("name", cp), ("flags", u32_), ("type", xt.t), ("offset", u32_)]);
        let class = self.mk_struct(
            "sim_xclass",
            &[("cls", vp), ("ctor", vp), ("nmethods", u32_), ("methods", vp), ("nattrs", u32_), ("attrs", vp)],
        );
        let module = self.mk_struct(
            "sim_module",
            &[("version", u32_), ("name", cp), ("nprocs", u32_), ("procs", vp), ("nclasses", u32_), ("classes", vp)],
        );
        let x = Xs { ty: xt, param, proc, attr, class, module };
        let mut done: HashMap<String, *mut gcc_jit_function> = HashMap::new();
        let mut procs = Vec::new();
        for (i, p) in d.procs.iter().enumerate() {
            procs.push(self.xproc(&x, p, None, &format!("p{}", i), &mut done));
        }
        let mut classes = Vec::new();
        for (ci, c) in d.classes.iter().enumerate() {
            let ctor = self.xproc(&x, &c.ctor, None, &format!("c{}k", ci), &mut done);
            let ctor_g = self.global(GLOBAL_INTERNAL, x.proc.t, &format!("{}__c{}ctor", m.name, ci));
            gcc_jit_global_set_initializer_rvalue(ctor_g, ctor);
            let mut methods = Vec::new();
            for (k, p) in c.methods.iter().enumerate() {
                methods.push(self.xproc(&x, p, Some(c.class), &format!("c{}m{}", ci, k), &mut done));
            }
            let methods_v = self.const_array(&format!("{}__c{}methods", m.name, ci), x.proc.t, methods);
            let mut attrs = Vec::new();
            for (k, a) in c.attrs.iter().enumerate() {
                let t = self.xtype(&x, &a.ty, &format!("c{}a{}", ci, k));
                let offset = self.struct_layout(a.st).offsets[a.field];
                attrs.push(self.construct(&x.attr, &[self.str_lit(&a.name), self.int(self.ty.u32_, a.flags as i64), t, self.int(self.ty.u32_, offset as i64)]));
            }
            let attrs_v = self.const_array(&format!("{}__c{}attrs", m.name, ci), x.attr.t, attrs);
            classes.push(self.construct(
                &x.class,
                &[
                    self.cast(self.addr(self.class_descs[c.class]), self.ty.void_ptr),
                    self.cast(self.addr(ctor_g), self.ty.void_ptr),
                    self.int(self.ty.u32_, c.methods.len() as i64),
                    methods_v,
                    self.int(self.ty.u32_, c.attrs.len() as i64),
                    attrs_v,
                ],
            ));
        }
        let procs_v = self.const_array(&format!("{}__procs", m.name), x.proc.t, procs);
        let classes_v = self.const_array(&format!("{}__classes", m.name), x.class.t, classes);
        let g = self.global(GLOBAL_EXPORTED, x.module.t, &format!("{}__module", m.name));
        let init = self.construct(
            &x.module,
            &[
                self.int(self.ty.u32_, 1),
                self.str_lit(&m.name),
                self.int(self.ty.u32_, d.procs.len() as i64),
                procs_v,
                self.int(self.ty.u32_, d.classes.len() as i64),
                classes_v,
            ],
        );
        gcc_jit_global_set_initializer_rvalue(g, init);
        if self.register {
            self.register_module(g);
        }
    }

    /// A function that registers the module's description, run when the
    /// object is loaded: libgccjit has no constructor attribute, so its
    /// address is put in `.init_array`, which the loader runs.
    unsafe fn register_module(&mut self, module: *mut gcc_jit_lvalue) {
        let m = self.m;
        let mut p = [gcc_jit_context_new_param(self.ctx, null_mut(), self.ty.void_ptr, cs("m").as_ptr())];
        let reg = gcc_jit_context_new_function(
            self.ctx,
            null_mut(),
            FUNCTION_IMPORTED,
            self.ty.bool_,
            cs("sim_register_module").as_ptr(),
            1,
            p.as_mut_ptr(),
            0,
        );
        let ctor = gcc_jit_context_new_function(
            self.ctx,
            null_mut(),
            FUNCTION_INTERNAL,
            self.ty.void,
            cs(&format!("{}__register", m.name)).as_ptr(),
            0,
            null_mut(),
            0,
        );
        let block = gcc_jit_function_new_block(ctor, cs("entry").as_ptr());
        let mut args = [self.cast(self.addr(module), self.ty.void_ptr)];
        let call = gcc_jit_context_new_call(self.ctx, null_mut(), reg, 1, args.as_mut_ptr());
        gcc_jit_block_add_eval(block, null_mut(), call);
        gcc_jit_block_end_with_void_return(block, null_mut());
        let entry = self.global(GLOBAL_EXPORTED, self.ty.fn_ptr, &format!("{}__register_entry", m.name));
        gcc_jit_global_set_initializer_rvalue(entry, self.fn_addr(ctor));
        gcc_jit_lvalue_set_link_section(entry, cs(".init_array").as_ptr());
    }

    /// The functions C programs call for the module's exports, converting
    /// C's values to Simula's and back, as the C backend writes them.
    unsafe fn exports(&mut self) {
        let m = self.m;
        for e in &m.exports {
            let mut params: Vec<*mut gcc_jit_param> = e
                .params
                .iter()
                .enumerate()
                .map(|(i, (_, t))| gcc_jit_context_new_param(self.ctx, null_mut(), self.export_ty(*t).0, cs(&format!("a{}", i)).as_ptr()))
                .collect();
            let (rt, rk) = self.export_ty(e.result);
            let func = gcc_jit_context_new_function(
                self.ctx,
                null_mut(),
                FUNCTION_EXPORTED,
                rt,
                cs(&e.name).as_ptr(),
                params.len() as c_int,
                params.as_mut_ptr(),
                0,
            );
            let mut fx = FnGen::bare(self, func);
            let arg = |fx: &mut FnGen, i: usize| -> V {
                let p = gcc_jit_param_as_rvalue(params[i]);
                let (t, k) = fx.g.export_ty(e.params[i].1);
                let v = V { rv: p, t, k };
                match e.params[i].1 {
                    ExportTy::Text => fx.call_rt("sim_cstr_text", vec![v]),
                    ExportTy::Handle(_) => fx.call_rt("sim_handle_get", vec![v]),
                    _ => v,
                }
            };
            let call = match &e.call {
                ExportCall::Proc(f) | ExportCall::New(f) => {
                    let mut args = vec![V { rv: fx.g.null(), t: fx.g.ty.void_ptr, k: K::Ptr }];
                    for i in 0..e.params.len() {
                        args.push(arg(&mut fx, i));
                    }
                    fx.call_func(*f, args)
                }
                ExportCall::Method { f, .. } => {
                    let o = arg(&mut fx, 0);
                    let mut args = vec![fx.call_rt("sim_chk", vec![o])];
                    for i in 1..e.params.len() {
                        args.push(arg(&mut fx, i));
                    }
                    fx.call_func(*f, args)
                }
                ExportCall::Virtual { slot, params: ps, result } => {
                    let o = arg(&mut fx, 0);
                    let o = fx.call_rt("sim_chk", vec![o]);
                    let tmp = fx.temp(fx.g.ty.object_ptr);
                    let o = fx.coerce(o, fx.g.ty.object_ptr, K::Ptr);
                    fx.assign(tmp, o.rv);
                    let o = V { rv: gcc_jit_lvalue_as_rvalue(tmp), t: fx.g.ty.object_ptr, k: K::Ptr };
                    let mut args = Vec::new();
                    for i in 1..e.params.len() {
                        args.push(arg(&mut fx, i));
                    }
                    fx.call_virtual(o, *slot, ps, *result, args)
                }
            };
            let result = match e.result {
                ExportTy::Void => None,
                ExportTy::Text => Some(fx.call_rt("sim_text_cstr_or_null", vec![call])),
                ExportTy::Handle(_) => Some(fx.call_rt("sim_handle_new", vec![call])),
                _ => Some(call),
            };
            match result {
                None => {
                    gcc_jit_block_add_eval(fx.cur, null_mut(), call.rv);
                    gcc_jit_block_end_with_void_return(fx.cur, null_mut());
                }
                Some(v) => {
                    let v = fx.coerce(v, rt, rk);
                    gcc_jit_block_end_with_return(fx.cur, null_mut(), v.rv);
                }
            }
        }
    }

    unsafe fn main(&mut self, main: FuncId) {
        let argv_t = gcc_jit_type_get_pointer(gcc_jit_type_get_pointer(self.ty.cchar));
        let mut params = [
            gcc_jit_context_new_param(self.ctx, null_mut(), self.ty.cint, cs("argc").as_ptr()),
            gcc_jit_context_new_param(self.ctx, null_mut(), argv_t, cs("argv").as_ptr()),
        ];
        let func = gcc_jit_context_new_function(
            self.ctx,
            null_mut(),
            FUNCTION_EXPORTED,
            self.ty.cint,
            cs("main").as_ptr(),
            2,
            params.as_mut_ptr(),
            0,
        );
        let mut fx = FnGen::bare(self, func);
        let argc = V { rv: gcc_jit_param_as_rvalue(params[0]), t: fx.g.ty.cint, k: K::CInt };
        let argv = V { rv: fx.g.cast(gcc_jit_param_as_rvalue(params[1]), fx.g.ty.void_ptr), t: fx.g.ty.void_ptr, k: K::Ptr };
        let init = fx.call_rt("sim_init", vec![argc, argv]);
        gcc_jit_block_add_eval(fx.cur, null_mut(), init.rv);
        let f = V { rv: fx.g.fn_addr(fx.g.funcs[main]), t: fx.g.ty.fn_ptr, k: K::Ptr };
        let r = fx.call_rt("sim_main", vec![f]);
        gcc_jit_block_end_with_return(fx.cur, null_mut(), r.rv);
    }
}

/// The translation of one function.
struct FnGen<'g, 'a> {
    g: &'g mut Gen<'a>,
    f: Option<&'a Function>,
    func: *mut gcc_jit_function,
    blocks: Vec<*mut gcc_jit_block>,
    cur: *mut gcc_jit_block,
    locals: Vec<L>,
    loc: *mut gcc_jit_location,
    saved_pos: *mut gcc_jit_lvalue,
    temps: usize,
}

impl<'g, 'a> FnGen<'g, 'a> {
    /// A function written here rather than translated: one block.
    unsafe fn bare(g: &'g mut Gen<'a>, func: *mut gcc_jit_function) -> FnGen<'g, 'a> {
        let cur = gcc_jit_function_new_block(func, cs("entry").as_ptr());
        FnGen { g, f: None, func, blocks: Vec::new(), cur, locals: Vec::new(), loc: null_mut(), saved_pos: null_mut(), temps: 0 }
    }

    unsafe fn new(g: &'g mut Gen<'a>, id: FuncId) -> FnGen<'g, 'a> {
        let m: &'a Module = g.m;
        let f = &m.functions[id];
        let func = g.funcs[id];
        let mut fx = FnGen::bare(g, func);
        fx.f = Some(f);
        fx.loc = gcc_jit_context_new_location(fx.g.ctx, fx.g.source.as_ptr(), f.line as c_int, 0);
        fx
    }

    fn func(&self) -> &'a Function {
        self.f.unwrap()
    }

    unsafe fn temp(&mut self, t: *mut gcc_jit_type) -> *mut gcc_jit_lvalue {
        self.temps += 1;
        gcc_jit_function_new_local(self.func, null_mut(), t, cs(&format!("_t{}", self.temps)).as_ptr())
    }

    unsafe fn assign(&mut self, l: *mut gcc_jit_lvalue, rv: *mut gcc_jit_rvalue) {
        gcc_jit_block_add_assignment(self.cur, self.loc, l, rv);
    }

    unsafe fn zero(&mut self, l: L) {
        let g = &*self.g;
        let rv = match l.k {
            K::Ptr => gcc_jit_context_null(g.ctx, l.t),
            K::Real => gcc_jit_context_new_rvalue_from_double(g.ctx, l.t, 0.0),
            K::Agg => {
                let mut args = [
                    g.cast(g.addr(l.lv), g.ty.void_ptr),
                    gcc_jit_context_new_rvalue_from_int(g.ctx, g.ty.cint, 0),
                    g.cast(gcc_jit_context_new_sizeof(g.ctx, l.t), g.ty.size_t),
                ];
                let call = gcc_jit_context_new_call(g.ctx, null_mut(), g.memset, 3, args.as_mut_ptr());
                gcc_jit_block_add_eval(self.cur, null_mut(), call);
                return;
            }
            K::Void => return,
            _ => gcc_jit_context_new_rvalue_from_int(g.ctx, l.t, 0),
        };
        self.assign(l.lv, rv);
    }

    unsafe fn emit(mut self) {
        let f = self.func();
        let g_ctx = self.g.ctx;
        // Locals, as the C backend declares them.
        for (i, l) in f.locals.iter().enumerate() {
            let (t, k) = self.g.ty(l.ty);
            if Some(i) == f.self_local {
                match f.frame {
                    FrameMode::Stack(st) => {
                        let ft = self.g.structs[st];
                        let frame = gcc_jit_function_new_local(self.func, null_mut(), ft, cs("_frame_s").as_ptr());
                        self.zero(L { lv: frame, t: ft, k: K::Agg, volatile: false });
                        let lv = gcc_jit_function_new_local(self.func, null_mut(), t, cs(&l.name).as_ptr());
                        self.assign(lv, self.g.addr(frame));
                        self.locals.push(L { lv, t, k, volatile: false });
                        continue;
                    }
                    FrameMode::Heap(st) => {
                        let lv = gcc_jit_function_new_local(self.func, null_mut(), t, cs(&l.name).as_ptr());
                        let frame = self.new_frame(st);
                        let frame = self.coerce(frame, t, k);
                        self.assign(lv, frame.rv);
                        self.locals.push(L { lv, t, k, volatile: false });
                        continue;
                    }
                    FrameMode::None => {}
                }
            }
            // Locals that can change between setjmp and a longjmp back must
            // be volatile to keep their values.
            let volatile = f.unwind && !matches!(l.ty, Ty::Text | Ty::Frame(_) | Ty::Unwind);
            let lt = if volatile { gcc_jit_type_get_volatile(t) } else { t };
            let lv = gcc_jit_function_new_local(self.func, null_mut(), lt, cs(&l.name).as_ptr());
            let local = L { lv, t, k, volatile };
            self.zero(local);
            self.locals.push(local);
        }
        let restores_pos = !matches!(f.kind, FuncKind::Main);
        if restores_pos {
            self.saved_pos = gcc_jit_function_new_local(self.func, null_mut(), self.g.pos_t, cs("_pos").as_ptr());
            self.assign(self.saved_pos, gcc_jit_lvalue_as_rvalue(self.g.sim_pos));
        }
        // The environment's code has no lines, and leaves the position its
        // caller's.
        let sets_source = f.blocks.iter().any(|b| b.stmts.iter().any(|s| matches!(s, Stmt::Line(_))));
        if sets_source {
            self.set_source();
        }
        // Where a jump out of a called procedure lands, with the position
        // that procedure's.
        let resumes: HashSet<BlockId> = f
            .blocks
            .iter()
            .filter_map(|b| match b.term {
                Some(Term::Setjmp { resume, .. }) => Some(resume),
                _ => None,
            })
            .collect();
        let order = reachable(f);
        self.blocks = (0..f.blocks.len()).map(|b| gcc_jit_function_new_block(self.func, cs(&format!("L{}", b)).as_ptr())).collect();
        gcc_jit_block_end_with_jump(self.cur, self.loc, self.blocks[0]);
        for (k, &b) in order.iter().enumerate() {
            let next = order.get(k + 1).copied();
            self.cur = self.blocks[b];
            if sets_source && resumes.contains(&b) {
                self.set_source();
            }
            let mut cur_line = 0;
            for s in &f.blocks[b].stmts {
                match s {
                    Stmt::Line(n) => {
                        self.loc = gcc_jit_context_new_location(g_ctx, self.g.source.as_ptr(), *n as c_int, 0);
                        if *n != cur_line {
                            let v = self.g.int(self.g.ty.u32_, *n as i64);
                            let line = gcc_jit_lvalue_access_field(self.g.sim_pos, null_mut(), self.g.pos_line);
                            self.assign(line, v);
                            cur_line = *n;
                        }
                    }
                    Stmt::Assign(p, v) => {
                        let l = self.place(p);
                        let v = self.val(v);
                        let v = self.coerce(v, l.t, l.k);
                        self.assign(l.lv, v.rv);
                    }
                    Stmt::Eval(v) => {
                        let v = self.val(v);
                        gcc_jit_block_add_eval(self.cur, self.loc, v.rv);
                    }
                }
            }
            self.term(f.blocks[b].term.as_ref().unwrap(), next, restores_pos);
        }
    }

    unsafe fn set_source(&mut self) {
        let source = gcc_jit_lvalue_access_field(self.g.sim_pos, null_mut(), self.g.pos_source);
        let lit = gcc_jit_context_new_string_literal(self.g.ctx, self.g.source.as_ptr());
        self.assign(source, lit);
    }

    unsafe fn term(&mut self, t: &Term, next: Option<BlockId>, restores_pos: bool) {
        let f = self.func();
        match t {
            Term::Jump(t) => gcc_jit_block_end_with_jump(self.cur, self.loc, self.blocks[*t]),
            Term::Branch(c, t, e) => {
                let c = self.val(c);
                let c = self.truth(c);
                gcc_jit_block_end_with_conditional(self.cur, self.loc, c, self.blocks[*t], self.blocks[*e]);
            }
            Term::Switch(v, ts) => {
                let v = self.val(v);
                let v = self.coerce(v, self.g.ty.i64_, K::Int);
                let mut cases: Vec<*mut gcc_jit_case> = ts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let n = self.g.int(self.g.ty.i64_, i as i64);
                        gcc_jit_context_new_case(self.g.ctx, n, n, self.blocks[*t])
                    })
                    .collect();
                // C's switch falls through to what follows when no case
                // matches.
                let default = self.blocks[next.unwrap_or(ts[0])];
                gcc_jit_block_end_with_switch(self.cur, self.loc, v.rv, default, cases.len() as c_int, cases.as_mut_ptr());
            }
            Term::Setjmp { buf, normal, resume } => {
                let g = &*self.g;
                let bytes = g.cast(g.addr(self.locals[*buf].lv), g.ty.u8_ptr);
                let jb = gcc_jit_context_new_array_access(g.ctx, null_mut(), bytes, g.int(g.ty.i64_, probe::UNWIND_JB as i64));
                let mut args = [g.cast(g.addr(jb), g.ty.void_ptr)];
                let r = gcc_jit_context_new_call(g.ctx, self.loc, g.setjmp, 1, args.as_mut_ptr());
                let c = gcc_jit_context_new_comparison(g.ctx, self.loc, COMPARISON_NE, r, gcc_jit_context_new_rvalue_from_int(g.ctx, g.ty.cint, 0));
                gcc_jit_block_end_with_conditional(self.cur, self.loc, c, self.blocks[*resume], self.blocks[*normal]);
            }
            Term::Unreachable => {
                let call = gcc_jit_context_new_call(self.g.ctx, null_mut(), self.g.unreachable, 0, null_mut());
                gcc_jit_block_add_eval(self.cur, null_mut(), call);
                self.end_any();
            }
            Term::Return(v) => {
                let v = v.as_ref().map(|v| self.val(v));
                if restores_pos {
                    self.assign(self.g.sim_pos, gcc_jit_lvalue_as_rvalue(self.saved_pos));
                }
                match v {
                    Some(v) => {
                        let (rt, rk) = self.g.ty(f.result);
                        let v = self.coerce(v, rt, rk);
                        gcc_jit_block_end_with_return(self.cur, self.loc, v.rv);
                    }
                    None => self.end_any(),
                }
            }
        }
    }

    /// Ends the current block with a return, of an undefined value if the
    /// function has a result: where control never arrives.
    unsafe fn end_any(&mut self) {
        let (rt, rk) = match self.f {
            Some(f) => self.g.ty(f.result),
            None => (self.g.ty.void, K::Void),
        };
        if rk == K::Void {
            gcc_jit_block_end_with_void_return(self.cur, self.loc);
        } else {
            let t = self.temp(rt);
            gcc_jit_block_end_with_return(self.cur, self.loc, gcc_jit_lvalue_as_rvalue(t));
        }
    }

    // ---- Conversions ---------------------------------------------------

    /// Converts as C converts a value assigned or passed to type `t`.
    unsafe fn coerce(&mut self, v: V, t: *mut gcc_jit_type, k: K) -> V {
        if v.t == t {
            return v;
        }
        let ok = (v.k.numeric() && k.numeric()) || (v.k == K::Ptr && k == K::Ptr);
        assert!(ok, "simc: libgccjit backend: cannot convert {:?} to {:?}", v.k, k);
        let rv = if k == K::Bool && v.k != K::Bool {
            let zero = if v.k == K::Real {
                gcc_jit_context_new_rvalue_from_double(self.g.ctx, v.t, 0.0)
            } else {
                gcc_jit_context_new_rvalue_from_int(self.g.ctx, v.t, 0)
            };
            gcc_jit_context_new_comparison(self.g.ctx, self.loc, COMPARISON_NE, v.rv, zero)
        } else {
            gcc_jit_context_new_cast(self.g.ctx, self.loc, v.rv, t)
        };
        V { rv, t, k }
    }

    unsafe fn truth(&mut self, v: V) -> *mut gcc_jit_rvalue {
        self.coerce(v, self.g.ty.bool_, K::Bool).rv
    }

    /// C's usual arithmetic conversions, with everything integral widened
    /// to sim_int: the type two operands are brought to.
    fn common(&self, a: V, b: V) -> (*mut gcc_jit_type, K) {
        if a.k == K::Ptr && b.k == K::Ptr {
            if a.t == b.t {
                (a.t, K::Ptr)
            } else {
                (self.g.ty.void_ptr, K::Ptr)
            }
        } else if a.k == K::Real || b.k == K::Real {
            (self.g.ty.f64_, K::Real)
        } else if a.k == K::Bool && b.k == K::Bool {
            (self.g.ty.bool_, K::Bool)
        } else {
            (self.g.ty.i64_, K::Int)
        }
    }

    // ---- Places --------------------------------------------------------

    unsafe fn param(&self, i: usize) -> *mut gcc_jit_param {
        gcc_jit_function_get_param(self.func, i as c_int)
    }

    unsafe fn place(&mut self, p: &Place) -> L {
        let f = self.func();
        let env = f.env.is_some() as usize;
        match p {
            Place::Local(l) => self.locals[*l],
            Place::Param(i) => {
                let (t, k) = self.g.ty(f.params[*i].1);
                L { lv: gcc_jit_param_as_lvalue(self.param(i + env)), t, k, volatile: false }
            }
            Place::Env => {
                let (t, k) = self.g.ty(f.env.unwrap());
                L { lv: gcc_jit_param_as_lvalue(self.param(0)), t, k, volatile: false }
            }
            Place::ObjOuter { base, .. } => {
                let b = self.val(base);
                let b = self.coerce(b, self.g.ty.object_ptr, K::Ptr);
                let outer = self.g.ty.object.fields[3];
                L { lv: gcc_jit_rvalue_dereference_field(b.rv, self.loc, outer), t: self.g.ty.void_ptr, k: K::Ptr, volatile: false }
            }
            Place::Field { base, st, field } => {
                let b = self.val(base);
                let pt = gcc_jit_type_get_pointer(self.g.structs[*st]);
                let b = self.coerce(b, pt, K::Ptr);
                let (t, k) = match &self.g.m.structs[*st].fields[*field].1 {
                    FieldKind::Header => (self.g.ty.object.t, K::Agg),
                    FieldKind::Prefix(p) => (self.g.structs[*p], K::Agg),
                    FieldKind::Outer(Some(s)) => (gcc_jit_type_get_pointer(self.g.structs[*s]), K::Ptr),
                    FieldKind::Outer(None) | FieldKind::System => (self.g.ty.void_ptr, K::Ptr),
                    FieldKind::Value(t) => self.g.ty(*t),
                };
                let lv = gcc_jit_rvalue_dereference_field(b.rv, self.loc, self.g.fields[*st][*field]);
                L { lv, t, k, volatile: false }
            }
            Place::Elem { arr, index, ty } => {
                let a = self.val(arr);
                let mut args = vec![a];
                let name = match index.len() {
                    1 => "sim_elem1",
                    2 => "sim_elem2",
                    _ => "sim_elemn",
                };
                if index.len() > 2 {
                    args.push(V { rv: self.g.int(self.g.ty.u32_, index.len() as i64), t: self.g.ty.u32_, k: K::U32 });
                    let list = self.int_list(index);
                    args.push(list);
                } else {
                    for i in index {
                        let v = self.val(i);
                        args.push(v);
                    }
                }
                let p = self.call_rt(name, args);
                let (t, k) = self.g.ty(*ty);
                let pt = gcc_jit_type_get_pointer(t);
                let lv = gcc_jit_rvalue_dereference(self.g.cast(p.rv, pt), self.loc);
                L { lv, t, k, volatile: false }
            }
            Place::Deref { ptr, ty } => {
                let p = self.val(ptr);
                let (t, k) = self.g.ty(*ty);
                let pt = gcc_jit_type_get_pointer(t);
                let lv = gcc_jit_rvalue_dereference(self.g.cast(p.rv, pt), self.loc);
                L { lv, t, k, volatile: false }
            }
        }
    }

    // ---- Values --------------------------------------------------------

    unsafe fn read(&mut self, l: L) -> V {
        let rv = gcc_jit_lvalue_as_rvalue(l.lv);
        let rv = if l.volatile && l.k != K::Agg { self.g.cast(rv, l.t) } else { rv };
        V { rv, t: l.t, k: l.k }
    }

    unsafe fn call_rt(&mut self, name: &'static str, args: Vec<V>) -> V {
        let (f, result, params) = self.g.runtime(name);
        let mut rvs = Vec::new();
        for (i, a) in args.into_iter().enumerate() {
            let a = match params.get(i) {
                Some(&p) => {
                    let (t, k) = self.g.rt_ty(p);
                    self.coerce(a, t, k)
                }
                None => a,
            };
            rvs.push(a.rv);
        }
        let rv = gcc_jit_context_new_call(self.g.ctx, self.loc, f, rvs.len() as c_int, rvs.as_mut_ptr());
        let (t, k) = self.g.rt_ty(result);
        V { rv, t, k }
    }

    /// A call of a SIR function, with the environment first if it has one.
    unsafe fn call_func(&mut self, f: FuncId, args: Vec<V>) -> V {
        let func = &self.g.m.functions[f];
        let mut tys: Vec<Ty> = func.env.into_iter().collect();
        tys.extend(func.params.iter().map(|(_, t)| *t));
        let mut rvs = Vec::new();
        for (a, t) in args.into_iter().zip(tys) {
            let (pt, pk) = self.g.ty(t);
            rvs.push(self.coerce(a, pt, pk).rv);
        }
        let rv = gcc_jit_context_new_call(self.g.ctx, self.loc, self.g.funcs[f], rvs.len() as c_int, rvs.as_mut_ptr());
        let (t, k) = self.g.ty(func.result);
        V { rv, t, k }
    }

    /// A call through a function pointer of the given parameter and result
    /// types.
    unsafe fn call_ptr(&mut self, fp: *mut gcc_jit_rvalue, params: &[(*mut gcc_jit_type, K)], result: Ty, args: Vec<V>) -> V {
        let (rt, rk) = self.g.ty(result);
        let mut pts: Vec<*mut gcc_jit_type> = params.iter().map(|p| p.0).collect();
        let ft = gcc_jit_context_new_function_ptr_type(self.g.ctx, null_mut(), rt, pts.len() as c_int, pts.as_mut_ptr(), 0);
        let fp = self.g.cast(fp, ft);
        let mut rvs = Vec::new();
        for (a, &(t, k)) in args.into_iter().zip(params) {
            rvs.push(self.coerce(a, t, k).rv);
        }
        let rv = gcc_jit_context_new_call_through_ptr(self.g.ctx, self.loc, fp, rvs.len() as c_int, rvs.as_mut_ptr());
        V { rv, t: rt, k: rk }
    }

    unsafe fn call_virtual(&mut self, o: V, slot: u32, params: &[Ty], result: Ty, args: Vec<V>) -> V {
        let slot_v = V { rv: self.g.int(self.g.ty.u32_, slot as i64), t: self.g.ty.u32_, k: K::U32 };
        let fp = self.call_rt("sim_virtual", vec![o, slot_v]);
        let mut ps = vec![(self.g.ty.object_ptr, K::Ptr)];
        ps.extend(params.iter().map(|t| self.g.ty(*t)));
        let mut all = vec![o];
        all.extend(args);
        self.call_ptr(fp.rv, &ps, result, all)
    }

    unsafe fn new_frame(&mut self, st: StructId) -> V {
        let size = gcc_jit_context_new_sizeof(self.g.ctx, self.g.structs[st]);
        let size = V { rv: size, t: self.g.ty.cint, k: K::CInt };
        let refs = self.g.cast(self.g.addr(self.g.frame_refs[st]), self.g.ty.void_ptr);
        self.call_rt("sim_alloc", vec![size, V { rv: refs, t: self.g.ty.void_ptr, k: K::Ptr }])
    }

    unsafe fn int_list(&mut self, xs: &[Value]) -> V {
        let at = gcc_jit_context_new_array_type(self.g.ctx, null_mut(), self.g.ty.i64_, xs.len() as c_int);
        let arr = self.temp(at);
        for (i, x) in xs.iter().enumerate() {
            let v = self.val(x);
            let v = self.coerce(v, self.g.ty.i64_, K::Int);
            let el = gcc_jit_context_new_array_access(self.g.ctx, null_mut(), gcc_jit_lvalue_as_rvalue(arr), self.g.int(self.g.ty.i64_, i as i64));
            self.assign(el, v.rv);
        }
        let first = gcc_jit_context_new_array_access(self.g.ctx, null_mut(), gcc_jit_lvalue_as_rvalue(arr), self.g.int(self.g.ty.i64_, 0));
        let p = self.g.addr(first);
        V { rv: p, t: gcc_jit_type_get_pointer(self.g.ty.i64_), k: K::Ptr }
    }

    /// A label, name or closure value, through a temporary: the struct
    /// `s`, whose two fields are of the types given.
    unsafe fn pair(&mut self, s: fn(&Types) -> &RtStruct, ta: (*mut gcc_jit_type, K), tb: (*mut gcc_jit_type, K), a: V, b: V) -> V {
        let (t, f0, f1) = {
            let rs = s(&self.g.ty);
            (rs.t, rs.fields[0], rs.fields[1])
        };
        let tmp = self.temp(t);
        let a = self.coerce(a, ta.0, ta.1);
        let b = self.coerce(b, tb.0, tb.1);
        let l0 = gcc_jit_lvalue_access_field(tmp, null_mut(), f0);
        self.assign(l0, a.rv);
        let l1 = gcc_jit_lvalue_access_field(tmp, null_mut(), f1);
        self.assign(l1, b.rv);
        V { rv: gcc_jit_lvalue_as_rvalue(tmp), t, k: K::Agg }
    }

    unsafe fn val(&mut self, v: &Value) -> V {
        let ctx = self.g.ctx;
        let loc = self.loc;
        match v {
            Value::Int(i) => V { rv: self.g.int(self.g.ty.i64_, *i), t: self.g.ty.i64_, k: K::Int },
            Value::Real(r) => V { rv: gcc_jit_context_new_rvalue_from_double(ctx, self.g.ty.f64_, *r), t: self.g.ty.f64_, k: K::Real },
            Value::Bool(b) => V { rv: gcc_jit_context_new_rvalue_from_int(ctx, self.g.ty.bool_, *b as c_int), t: self.g.ty.bool_, k: K::Bool },
            Value::Char(c) => V { rv: gcc_jit_context_new_rvalue_from_int(ctx, self.g.ty.u8_, *c as c_int), t: self.g.ty.u8_, k: K::Char },
            Value::Text(i) => V { rv: gcc_jit_lvalue_as_rvalue(self.g.texts[*i]), t: self.g.ty.text.t, k: K::Agg },
            Value::Notext => V { rv: gcc_jit_lvalue_as_rvalue(self.g.notext), t: self.g.ty.text.t, k: K::Agg },
            Value::Null => V { rv: self.g.null(), t: self.g.ty.void_ptr, k: K::Ptr },
            Value::Use(p) => {
                let l = self.place(p);
                let v = self.read(l);
                match p {
                    Place::ObjOuter { outer: Some(st), .. } => {
                        let pt = gcc_jit_type_get_pointer(self.g.structs[*st]);
                        self.coerce(v, pt, K::Ptr)
                    }
                    _ => v,
                }
            }
            Value::AddrOf(p) => {
                let l = self.place(p);
                let pt = gcc_jit_type_get_pointer(l.t);
                let a = self.g.addr(l.lv);
                let a = if l.volatile { self.g.cast(a, pt) } else { a };
                V { rv: a, t: pt, k: K::Ptr }
            }
            Value::Unop(op, x) => {
                let x = self.val(x);
                match op {
                    UnOp::Neg => {
                        let x = if x.k == K::Real { x } else { self.coerce(x, self.g.ty.i64_, K::Int) };
                        V { rv: gcc_jit_context_new_unary_op(ctx, loc, UNARY_OP_MINUS, x.t, x.rv), ..x }
                    }
                    UnOp::Not => {
                        let b = self.truth(x);
                        let rv = gcc_jit_context_new_unary_op(ctx, loc, UNARY_OP_LOGICAL_NEGATE, self.g.ty.bool_, b);
                        V { rv, t: self.g.ty.bool_, k: K::Bool }
                    }
                }
            }
            Value::Binop(op, l, r) => {
                let a = self.val(l);
                let b = self.val(r);
                match op {
                    BinOp::And | BinOp::Or => {
                        let a = self.truth(a);
                        let b = self.truth(b);
                        let o = if *op == BinOp::And { BINARY_OP_LOGICAL_AND } else { BINARY_OP_LOGICAL_OR };
                        let rv = gcc_jit_context_new_binary_op(ctx, loc, o, self.g.ty.bool_, a, b);
                        V { rv, t: self.g.ty.bool_, k: K::Bool }
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let (t, k) = self.common(a, b);
                        let a = self.coerce(a, t, k);
                        let b = self.coerce(b, t, k);
                        let o = match op {
                            BinOp::Eq => COMPARISON_EQ,
                            BinOp::Ne => COMPARISON_NE,
                            BinOp::Lt => COMPARISON_LT,
                            BinOp::Le => COMPARISON_LE,
                            BinOp::Gt => COMPARISON_GT,
                            _ => COMPARISON_GE,
                        };
                        let rv = gcc_jit_context_new_comparison(ctx, loc, o, a.rv, b.rv);
                        V { rv, t: self.g.ty.bool_, k: K::Bool }
                    }
                    _ => {
                        let (t, k) = self.common(a, b);
                        let (t, k) = if k == K::Bool { (self.g.ty.i64_, K::Int) } else { (t, k) };
                        let a = self.coerce(a, t, k);
                        let b = self.coerce(b, t, k);
                        let o = match op {
                            BinOp::Add => BINARY_OP_PLUS,
                            BinOp::Sub => BINARY_OP_MINUS,
                            BinOp::Mul => BINARY_OP_MULT,
                            _ => BINARY_OP_DIVIDE,
                        };
                        V { rv: gcc_jit_context_new_binary_op(ctx, loc, o, t, a.rv, b.rv), t, k }
                    }
                }
            }
            Value::Cast(t, x) => {
                let x = self.val(x);
                let (t, k) = self.g.ty(*t);
                self.coerce(x, t, k)
            }
            Value::Call { f, env, args } => {
                let mut vs = Vec::new();
                if let Some(e) = env {
                    vs.push(self.val(e));
                }
                for a in args {
                    vs.push(self.val(a));
                }
                self.call_func(*f, vs)
            }
            Value::CallVirtual { obj, slot, params, result, args } => {
                let o = self.val(obj);
                let o = self.coerce(o, self.g.ty.object_ptr, K::Ptr);
                let vs: Vec<V> = args.iter().map(|a| self.val(a)).collect();
                self.call_virtual(o, *slot, params, *result, vs)
            }
            Value::Runtime { name, args } => {
                let vs: Vec<V> = args.iter().map(|a| self.val(a)).collect();
                self.call_rt(name, vs)
            }
            Value::ClassDesc(c) => {
                let g = &*self.g;
                V { rv: g.addr(g.class_descs[*c]), t: gcc_jit_type_get_pointer(g.ty.class.t), k: K::Ptr }
            }
            Value::NewFrame(st) => self.new_frame(*st),
            Value::SizeOf(t) => {
                let (gt, _) = self.g.ty(*t);
                V { rv: gcc_jit_context_new_sizeof(ctx, gt), t: self.g.ty.cint, k: K::CInt }
            }
            Value::IntList(xs) => self.int_list(xs),
            Value::Cond(c, t, e) => {
                let c = self.val(c);
                let c = self.truth(c);
                let bt = gcc_jit_function_new_block(self.func, null_mut());
                let be = gcc_jit_function_new_block(self.func, null_mut());
                let join = gcc_jit_function_new_block(self.func, null_mut());
                gcc_jit_block_end_with_conditional(self.cur, loc, c, bt, be);
                self.cur = bt;
                let tv = self.val(t);
                let t_end = self.cur;
                self.cur = be;
                let ev = self.val(e);
                let e_end = self.cur;
                let (rt, rk) = if tv.k == K::Agg || tv.t == ev.t { (tv.t, tv.k) } else { self.common(tv, ev) };
                let tmp = self.temp(rt);
                self.cur = t_end;
                let tv = self.coerce(tv, rt, rk);
                self.assign(tmp, tv.rv);
                gcc_jit_block_end_with_jump(self.cur, loc, join);
                self.cur = e_end;
                let ev = self.coerce(ev, rt, rk);
                self.assign(tmp, ev.rv);
                gcc_jit_block_end_with_jump(self.cur, loc, join);
                self.cur = join;
                V { rv: gcc_jit_lvalue_as_rvalue(tmp), t: rt, k: rk }
            }
            Value::Label { frame, index } => {
                let fr = self.val(frame);
                let i = V { rv: self.g.int(self.g.ty.cint, *index as i64), t: self.g.ty.cint, k: K::CInt };
                let (vp, ci) = ((self.g.ty.void_ptr, K::Ptr), (self.g.ty.cint, K::CInt));
                self.pair(|t| &t.label, vp, ci, fr, i)
            }
            Value::CallC { f, args } => {
                let c = &self.g.m.c_functions[*f];
                let mut rvs = Vec::new();
                for (a, &t) in args.iter().zip(&c.params) {
                    let v = self.val(a);
                    let (pt, pk) = self.g.c_ty(t);
                    rvs.push(self.coerce(v, pt, pk).rv);
                }
                let rv = gcc_jit_context_new_call(ctx, loc, self.g.c_funcs[*f], rvs.len() as c_int, rvs.as_mut_ptr());
                let (t, k) = self.g.c_ty(c.result);
                V { rv, t, k }
            }
            Value::MakeClosure { f, env } => {
                let fp = V { rv: self.g.fn_addr(self.g.funcs[*f]), t: self.g.ty.fn_ptr, k: K::Ptr };
                let e = self.val(env);
                let (fpt, vp) = ((self.g.ty.fn_ptr, K::Ptr), (self.g.ty.void_ptr, K::Ptr));
                self.pair(|t| &t.closure, fpt, vp, fp, e)
            }
            Value::VirtualClosure { obj, slot } => {
                let o = self.val(obj);
                let slot_v = V { rv: self.g.int(self.g.ty.u32_, *slot as i64), t: self.g.ty.u32_, k: K::U32 };
                let fp = self.call_rt("sim_virtual", vec![o, slot_v]);
                let o = self.val(obj);
                let (fpt, vp) = ((self.g.ty.fn_ptr, K::Ptr), (self.g.ty.void_ptr, K::Ptr));
                self.pair(|t| &t.closure, fpt, vp, fp, o)
            }
            Value::CallClosure { closure, params, result, args } => {
                let c = self.val(closure);
                let fp = gcc_jit_rvalue_access_field(c.rv, loc, self.g.ty.closure.fields[0]);
                let c = self.val(closure);
                let env = gcc_jit_rvalue_access_field(c.rv, loc, self.g.ty.closure.fields[1]);
                let mut ps = vec![(self.g.ty.void_ptr, K::Ptr)];
                ps.extend(params.iter().map(|t| self.g.ty(*t)));
                let mut vs = vec![V { rv: env, t: self.g.ty.void_ptr, k: K::Ptr }];
                for a in args {
                    vs.push(self.val(a));
                }
                self.call_ptr(fp, &ps, *result, vs)
            }
            Value::MakeName { f, env } => {
                let fp = V { rv: self.g.fn_addr(self.g.funcs[*f]), t: self.g.ty.fn_ptr, k: K::Ptr };
                let e = self.val(env);
                let (fpt, vp) = ((self.g.ty.fn_ptr, K::Ptr), (self.g.ty.void_ptr, K::Ptr));
                self.pair(|t| &t.name, fpt, vp, fp, e)
            }
            Value::CallName { name, ty, op, arg, loc: at } => {
                let n = self.val(name);
                let fp = gcc_jit_rvalue_access_field(n.rv, loc, self.g.ty.name.fields[0]);
                let n = self.val(name);
                let env = gcc_jit_rvalue_access_field(n.rv, loc, self.g.ty.name.fields[1]);
                let tv = self.g.ty(*ty);
                let ps = [(self.g.ty.void_ptr, K::Ptr), (self.g.ty.i64_, K::Int), tv, (self.g.ty.void_ptr, K::Ptr)];
                let a = self.val(arg);
                let l = self.val(at);
                let l = self.coerce(l, self.g.ty.void_ptr, K::Ptr);
                let vs = vec![
                    V { rv: env, t: self.g.ty.void_ptr, k: K::Ptr },
                    V { rv: self.g.int(self.g.ty.i64_, *op), t: self.g.ty.i64_, k: K::Int },
                    a,
                    l,
                ];
                self.call_ptr(fp, &ps, *ty, vs)
            }
        }
    }
}

/// Reachable blocks in their original order.
fn reachable(f: &Function) -> Vec<BlockId> {
    let mut seen = vec![false; f.blocks.len()];
    let mut stack = vec![0];
    while let Some(b) = stack.pop() {
        if seen[b] {
            continue;
        }
        seen[b] = true;
        match f.blocks[b].term.as_ref().unwrap() {
            Term::Jump(t) => stack.push(*t),
            Term::Branch(_, t, e) => {
                stack.push(*t);
                stack.push(*e);
            }
            Term::Switch(_, ts) => stack.extend(ts.iter().copied()),
            Term::Setjmp { normal, resume, .. } => {
                stack.push(*normal);
                stack.push(*resume);
            }
            Term::Return(_) | Term::Unreachable => {}
        }
    }
    (0..f.blocks.len()).filter(|&b| seen[b]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runtime structs mirrored here have the layout the C compiler
    /// gives simrt.h's, by the rules frames are laid out by.
    #[test]
    fn runtime_layouts_match_c() {
        let p = (8, 8);
        let u32_ = (4, 4);
        let object = layout(&[p, u32_, u32_, p, p]);
        assert_eq!((object.size, object.align, object.offsets[3]), (probe::OBJECT_SIZE, probe::OBJECT_ALIGN, probe::OBJECT_OUTER));
        let text = layout(&[p, u32_, u32_, u32_]);
        assert_eq!((text.size, text.align, text.offsets[0]), (probe::TEXT_SIZE, probe::TEXT_ALIGN, probe::TEXT_OBJ));
        assert_eq!(layout(&[u32_, (1, 1), p]).size, probe::TEXTOBJ_SIZE);
        let label = layout(&[p, u32_]);
        assert_eq!((label.size, label.align, label.offsets[0]), (probe::LABEL_SIZE, probe::LABEL_ALIGN, probe::LABEL_FRAME));
        let pair = layout(&[p, p]);
        assert_eq!((pair.size, pair.align, pair.offsets[1]), (probe::NAME_SIZE, probe::NAME_ALIGN, probe::NAME_ENV));
        assert_eq!((pair.size, pair.align, pair.offsets[1]), (probe::CLOSURE_SIZE, probe::CLOSURE_ALIGN, probe::CLOSURE_ENV));
        let class = layout(&[p, p, u32_, p, u32_, p, p, p, (1, 1), (1, 1)]);
        assert_eq!((class.size, class.offsets[8], class.offsets[9]), (probe::CLASS_SIZE, probe::CLASS_MAY_DETACH, probe::CLASS_BLOCK));
    }
}
