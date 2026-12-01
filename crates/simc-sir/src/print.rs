//! A readable dump of a SIR module, in the notation of docs/design.md.

use crate::sir::*;
use std::fmt::Write;

pub fn print(m: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "module {}  source {}", m.name, m.source);
    for (i, t) in m.texts.iter().enumerate() {
        let _ = writeln!(out, "text {} = {:?}", i, String::from_utf8_lossy(t));
    }
    for s in &m.structs {
        let fields: Vec<String> = s.fields.iter().map(|(n, k)| format!("{}: {}", n, field_kind(m, k))).collect();
        let kind = if s.class.is_some() { "struct" } else { "frame" };
        let _ = writeln!(out, "{} {} ({})", kind, s.name, fields.join(", "));
    }
    for c in &m.classes {
        let prefix = c.prefix.map(|p| format!("  prefix {}", m.classes[p].name)).unwrap_or_default();
        let _ = writeln!(
            out,
            "class {}{}  depth {}{}  struct {}  body {}  new {}",
            c.name,
            prefix,
            c.depth,
            if c.may_detach { "  may_detach" } else { "" },
            m.structs[c.st].name,
            m.functions[c.body].name,
            m.functions[c.ctor].name
        );
        if !c.vtable.is_empty() {
            let v: Vec<&str> = c.vtable.iter().map(|f| f.map_or("-", |f| m.functions[f].name.as_str())).collect();
            let _ = writeln!(out, "  virtual [{}]", v.join(", "));
        }
    }
    for f in &m.functions {
        out.push('\n');
        function(m, f, &mut out);
    }
    out
}

fn ty(m: &Module, t: Ty) -> String {
    match t {
        Ty::Int => "Int".into(),
        Ty::Real => "Real".into(),
        Ty::Bool => "Bool".into(),
        Ty::Char => "Char".into(),
        Ty::Text => "Text".into(),
        Ty::Ptr(s) => format!("Ptr({})", m.structs[s].name),
        Ty::Frame(s) => format!("Frame({})", m.structs[s].name),
        Ty::Object => "Object".into(),
        Ty::Array => "Array".into(),
        Ty::Label => "Label".into(),
        Ty::Unwind => "Unwind".into(),
        Ty::Name => "Name".into(),
        Ty::Opaque => "Opaque".into(),
        Ty::Closure => "Closure".into(),
        Ty::Void => "Void".into(),
    }
}

fn field_kind(m: &Module, k: &FieldKind) -> String {
    match k {
        FieldKind::Header => "Header".into(),
        FieldKind::Prefix(s) => format!("Prefix({})", m.structs[*s].name),
        FieldKind::Outer(Some(s)) => format!("Outer({})", m.structs[*s].name),
        FieldKind::Outer(None) => "Outer".into(),
        FieldKind::System => "System".into(),
        FieldKind::Value(t) => ty(m, *t),
    }
}

fn function(m: &Module, f: &Function, out: &mut String) {
    let mut params: Vec<String> = f.env.iter().map(|e| format!("env: {}", ty(m, *e))).collect();
    params.extend(f.params.iter().map(|(n, t)| format!("{}: {}", n, ty(m, *t))));
    let kind = match f.kind {
        FuncKind::Proc => "Proc".to_string(),
        FuncKind::ClassBody { level, .. } => format!("ClassBody({})", level),
        FuncKind::Ctor(c) => format!("New({})", m.classes[c].name),
        FuncKind::Main => "Main".to_string(),
    };
    let frame = match f.frame {
        FrameMode::None => "None".to_string(),
        FrameMode::Stack(s) => format!("Stack({})", m.structs[s].name),
        FrameMode::Heap(s) => format!("Heap({})", m.structs[s].name),
    };
    let unwind = if f.unwind { "   unwind" } else { "" };
    let _ = writeln!(
        out,
        "function {} ({}) : {}   kind {}   frame {}{}",
        f.name,
        params.join(", "),
        ty(m, f.result),
        kind,
        frame,
        unwind
    );
    if !f.locals.is_empty() {
        let locals: Vec<String> = f.locals.iter().map(|l| format!("{}: {}", l.name, ty(m, l.ty))).collect();
        let _ = writeln!(out, "  locals ({})", locals.join(", "));
    }
    let p = Printer { m, f };
    for (i, b) in f.blocks.iter().enumerate() {
        let _ = writeln!(out, "  b{}:", i);
        for s in &b.stmts {
            let line = match s {
                Stmt::Line(n) => format!("Line {}", n),
                Stmt::Assign(pl, v) => format!("{} := {}", p.place(pl), p.val(v)),
                Stmt::Eval(v) => p.val(v),
            };
            let _ = writeln!(out, "       {}", line);
        }
        let term = match &b.term {
            Some(Term::Jump(t)) => format!("Jump b{}", t),
            Some(Term::Branch(c, t, e)) => format!("Branch {} b{} b{}", p.val(c), t, e),
            Some(Term::Switch(v, ts)) => {
                let ts: Vec<String> = ts.iter().map(|t| format!("b{}", t)).collect();
                format!("Switch {} [{}]", p.val(v), ts.join(" "))
            }
            Some(Term::Return(Some(v))) => format!("Return {}", p.val(v)),
            Some(Term::Return(None)) => "Return".into(),
            Some(Term::Setjmp { buf, normal, resume }) => {
                format!("Setjmp {} b{} resume b{}", f.locals[*buf].name, normal, resume)
            }
            Some(Term::Unreachable) => "Unreachable".into(),
            None => "<open>".into(),
        };
        let _ = writeln!(out, "       {}", term);
    }
}

struct Printer<'a> {
    m: &'a Module,
    f: &'a Function,
}

impl Printer<'_> {
    fn place(&self, p: &Place) -> String {
        match p {
            Place::Local(l) => self.f.locals[*l].name.clone(),
            Place::Param(i) => self.f.params[*i].0.clone(),
            Place::Env => "env".into(),
            Place::ObjOuter { base, .. } => format!("{}.outer", self.val(base)),
            Place::Elem { arr, index, .. } => {
                let i: Vec<String> = index.iter().map(|x| self.val(x)).collect();
                format!("{}[{}]", self.val(arr), i.join(", "))
            }
            Place::Field { base, st, field } => {
                let s = &self.m.structs[*st];
                format!("{}.{}::{}", self.val(base), s.name, s.fields[*field].0)
            }
            Place::Deref { ptr, .. } => format!("*{}", self.val(ptr)),
        }
    }

    fn val(&self, v: &Value) -> String {
        match v {
            Value::Int(i) => i.to_string(),
            Value::Real(r) => format!("{:?}", r),
            Value::Bool(b) => b.to_string(),
            Value::Char(c) => format!("'{}'", *c as char),
            Value::Text(i) => format!("text{}", i),
            Value::Notext => "notext".into(),
            Value::Null => "none".into(),
            Value::Use(p) => self.place(p),
            Value::AddrOf(p) => format!("&{}", self.place(p)),
            Value::Unop(op, x) => format!("({:?} {})", op, self.val(x)),
            Value::Binop(op, l, r) => format!("({:?} {} {})", op, self.val(l), self.val(r)),
            Value::Cast(t, x) => format!("Cast({}, {})", ty(self.m, *t), self.val(x)),
            Value::Call { f, env, args } => {
                let mut a: Vec<String> = env.iter().map(|e| self.val(e)).collect();
                a.extend(args.iter().map(|x| self.val(x)));
                format!("Call {} ({})", self.m.functions[*f].name, a.join(", "))
            }
            Value::CallVirtual { obj, slot, args, .. } => {
                let mut a = vec![self.val(obj)];
                a.extend(args.iter().map(|x| self.val(x)));
                format!("CallVirtual [{}] ({})", slot, a.join(", "))
            }
            Value::Runtime { name, args } => {
                let a: Vec<String> = args.iter().map(|x| self.val(x)).collect();
                format!("Runtime {:?} ({})", name, a.join(", "))
            }
            Value::ClassDesc(c) => format!("Class({})", self.m.classes[*c].name),
            Value::NewFrame(s) => format!("NewFrame({})", self.m.structs[*s].name),
            Value::SizeOf(t) => format!("SizeOf({})", ty(self.m, *t)),
            Value::IntList(xs) => {
                let a: Vec<String> = xs.iter().map(|x| self.val(x)).collect();
                format!("[{}]", a.join(", "))
            }
            Value::Cond(c, t, e) => format!("(if {} then {} else {})", self.val(c), self.val(t), self.val(e)),
            Value::Label { frame, index } => format!("Label({}, {})", self.val(frame), index),
            Value::CallC { f, args } => {
                let a: Vec<String> = args.iter().map(|x| self.val(x)).collect();
                format!("CallC {} ({})", self.m.c_functions[*f].name, a.join(", "))
            }
            Value::MakeClosure { f, env } => format!("Closure({}, {})", self.m.functions[*f].name, self.val(env)),
            Value::VirtualClosure { obj, slot } => format!("VirtualClosure({}, [{}])", self.val(obj), slot),
            Value::CallClosure { closure, args, .. } => {
                let a: Vec<String> = args.iter().map(|x| self.val(x)).collect();
                format!("CallClosure {} ({})", self.val(closure), a.join(", "))
            }
            Value::MakeName { f, env } => format!("Name({}, {})", self.m.functions[*f].name, self.val(env)),
            Value::CallName { name, op, arg, loc, .. } => {
                format!("CallName {} ({}, {}, {})", self.val(name), op, self.val(arg), self.val(loc))
            }
        }
    }
}
