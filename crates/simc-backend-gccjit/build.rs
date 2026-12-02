//! Links libgccjit, and reads the runtime's interface from runtime/simrt.h:
//! the signature of each function it declares, and the sizes and offsets of
//! the structs generated code shares with it, measured by compiling a probe
//! with the C compiler.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../runtime");
    let header = runtime.join("simrt.h");
    println!("cargo:rerun-if-changed={}", header.display());
    println!("cargo:rerun-if-env-changed=CC");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    let lib = Command::new(&cc).arg("-print-file-name=libgccjit.so").output().expect("cannot run the C compiler");
    let lib = PathBuf::from(String::from_utf8_lossy(&lib.stdout).trim());
    if let Some(dir) = lib.parent().filter(|_| lib.is_absolute()) {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    println!("cargo:rustc-link-lib=dylib=gccjit");

    let text = std::fs::read_to_string(&header).unwrap();
    std::fs::write(out.join("signatures.rs"), signatures(&text)).unwrap();
    std::fs::write(out.join("probe.rs"), probe(&cc, &runtime, &out)).unwrap();
}

/// The runtime's functions as a table of (name, result, parameters,
/// variadic), in the types of `RtTy`.
fn signatures(text: &str) -> String {
    let joined = text.replace("\\\n", " ");
    let mut s = String::new();
    let mut rest = joined.as_str();
    while let Some(i) = rest.find("/*") {
        s.push_str(&rest[..i]);
        rest = &rest[i + rest[i..].find("*/").unwrap() + 2..];
    }
    s.push_str(rest);
    let s: String = s.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
    let mut top = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ if depth == 0 => top.push(c),
            _ => {}
        }
    }
    let mut rows = Vec::new();
    for decl in top.split(';') {
        let d = decl.split_whitespace().collect::<Vec<_>>().join(" ");
        let d = d.trim_start_matches("_Noreturn ").to_string();
        if d.is_empty() || !d.contains('(') || d.starts_with("typedef") || d.starts_with("extern") {
            continue;
        }
        if d.contains("(*sim_virtual") {
            rows.push("(\"sim_virtual\", RtTy::FnPtr, &[RtTy::VoidPtr, RtTy::U32], false)".to_string());
            continue;
        }
        let open = d.find('(').unwrap();
        let close = d.rfind(')').unwrap();
        let head = d[..open].trim();
        let name_start = head.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
        let name = &head[name_start..];
        let result = ty(head[..name_start].trim(), name);
        let mut params = Vec::new();
        let mut variadic = false;
        let inner = &d[open + 1..close];
        let mut level = 0;
        let mut cur = String::new();
        let mut parts = Vec::new();
        for c in inner.chars() {
            match c {
                '(' => level += 1,
                ')' => level -= 1,
                ',' if level == 0 => {
                    parts.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => {}
            }
            cur.push(c);
        }
        parts.push(cur);
        for p in parts {
            let p = p.trim();
            if p == "void" || p.is_empty() {
                continue;
            }
            if p == "..." {
                variadic = true;
                continue;
            }
            if p.contains("(*") {
                params.push("RtTy::FnPtr".to_string());
                continue;
            }
            let spaced = p.replace('*', " * ");
            let mut toks: Vec<&str> = spaced.split_whitespace().collect();
            let last = *toks.last().unwrap();
            let typeish = ["int", "char", "bool", "void", "size_t", "uint32_t", "const"];
            if toks.len() >= 2 && last != "*" && !typeish.contains(&last) && !last.starts_with("sim_") {
                toks.pop();
            }
            params.push(ty(&toks.join(" "), name));
        }
        rows.push(format!("(\"{}\", {}, &[{}], {})", name, result, params.join(", "), variadic));
    }
    format!("pub const SIGNATURES: &[(&str, RtTy, &[RtTy], bool)] = &[\n    {},\n];\n", rows.join(",\n    "))
}

fn ty(t: &str, func: &str) -> String {
    let t = t.replace('*', " * ").split_whitespace().collect::<Vec<_>>().join(" ").replace("* *", "**");
    let r = match t.as_str() {
        "void" => "Void",
        "bool" => "Bool",
        "int" => "CInt",
        "uint32_t" => "U32",
        "size_t" => "SizeT",
        "sim_int" => "Int",
        "sim_real" => "Real",
        "sim_char" => "Char",
        "sim_text" => "Text",
        "sim_label" => "Label",
        "sim_closure" => "Closure",
        "sim_name" => "Name",
        "sim_text *" => "TextPtr",
        "sim_handle" | "sim_runtime *" | "void *" | "const void *" | "sim_object *" | "sim_array *" | "const sim_array *" | "const sim_class *"
        | "sim_int *" | "const sim_int *" | "const uint32_t *" | "sim_unwind *" | "char *" | "const char *" | "char **" | "void **" => "VoidPtr",
        _ => panic!("simrt.h: {}: no libgccjit type for '{}'", func, t),
    };
    format!("RtTy::{}", r)
}

/// Sizes, alignments and offsets of the runtime's structs, from the C
/// compiler.
fn probe(cc: &str, runtime: &Path, out: &Path) -> String {
    let items: &[(&str, &str)] = &[
        ("OBJECT_SIZE", "sizeof (sim_object)"),
        ("OBJECT_ALIGN", "_Alignof (sim_object)"),
        ("OBJECT_OUTER", "offsetof (sim_object, outer)"),
        ("CALLARG_SIZE", "sizeof (sim_callarg)"),
        ("TEXT_SIZE", "sizeof (sim_text)"),
        ("TEXT_ALIGN", "_Alignof (sim_text)"),
        ("TEXT_OBJ", "offsetof (sim_text, obj)"),
        ("TEXTOBJ_SIZE", "sizeof (sim_textobj)"),
        ("LABEL_SIZE", "sizeof (sim_label)"),
        ("LABEL_ALIGN", "_Alignof (sim_label)"),
        ("LABEL_FRAME", "offsetof (sim_label, frame)"),
        ("NAME_SIZE", "sizeof (sim_name)"),
        ("NAME_ALIGN", "_Alignof (sim_name)"),
        ("NAME_ENV", "offsetof (sim_name, env)"),
        ("CLOSURE_SIZE", "sizeof (sim_closure)"),
        ("CLOSURE_ALIGN", "_Alignof (sim_closure)"),
        ("CLOSURE_ENV", "offsetof (sim_closure, env)"),
        ("UNWIND_SIZE", "sizeof (sim_unwind)"),
        ("UNWIND_ALIGN", "_Alignof (sim_unwind)"),
        ("UNWIND_JB", "offsetof (sim_unwind, jb)"),
        ("CLASS_SIZE", "sizeof (sim_class)"),
        ("CLASS_MAY_DETACH", "offsetof (sim_class, may_detach)"),
        ("CLASS_BLOCK", "offsetof (sim_class, block)"),
    ];
    let mut c = String::from("#include \"simrt.h\"\n#include <stddef.h>\n#include <stdio.h>\nint main (void)\n{\n");
    for (name, expr) in items {
        c.push_str(&format!("  printf (\"pub const {}: u64 = %zu;\\n\", (size_t) {});\n", name, expr));
    }
    c.push_str("  return 0;\n}\n");
    let src = out.join("probe.c");
    let exe = out.join("probe");
    std::fs::write(&src, c).unwrap();
    let st = Command::new(cc).arg("-std=gnu11").arg("-I").arg(runtime).arg("-o").arg(&exe).arg(&src).status().unwrap();
    assert!(st.success(), "cannot compile the runtime probe");
    let o = Command::new(&exe).output().unwrap();
    assert!(o.status.success(), "the runtime probe failed");
    String::from_utf8(o.stdout).unwrap()
}
