//! The part of libgccjit's C interface the backend uses (libgccjit.h, GCC
//! 14 and later).

#![allow(non_camel_case_types, dead_code)]

use std::os::raw::{c_char, c_double, c_int, c_long, c_void};

macro_rules! opaque {
    ($($name:ident),*) => {
        $(#[repr(C)] pub struct $name { _p: [u8; 0] })*
    };
}

opaque!(
    gcc_jit_context,
    gcc_jit_result,
    gcc_jit_location,
    gcc_jit_type,
    gcc_jit_field,
    gcc_jit_struct,
    gcc_jit_function,
    gcc_jit_block,
    gcc_jit_rvalue,
    gcc_jit_lvalue,
    gcc_jit_param,
    gcc_jit_case
);

pub const STR_OPTION_PROGNAME: c_int = 0;
pub const INT_OPTION_OPTIMIZATION_LEVEL: c_int = 0;
pub const BOOL_OPTION_DEBUGINFO: c_int = 0;
pub const OUTPUT_KIND_OBJECT_FILE: c_int = 1;

pub const TYPE_VOID: c_int = 0;
pub const TYPE_VOID_PTR: c_int = 1;
pub const TYPE_BOOL: c_int = 2;
pub const TYPE_CHAR: c_int = 3;
pub const TYPE_INT: c_int = 8;
pub const TYPE_LONG: c_int = 10;
pub const TYPE_DOUBLE: c_int = 15;
pub const TYPE_CONST_CHAR_PTR: c_int = 17;
pub const TYPE_SIZE_T: c_int = 18;
pub const TYPE_UINT8_T: c_int = 23;
pub const TYPE_UINT32_T: c_int = 25;
pub const TYPE_INT64_T: c_int = 31;

pub const FUNCTION_EXPORTED: c_int = 0;
pub const FUNCTION_INTERNAL: c_int = 1;
pub const FUNCTION_IMPORTED: c_int = 2;

pub const GLOBAL_EXPORTED: c_int = 0;
pub const GLOBAL_INTERNAL: c_int = 1;
pub const GLOBAL_IMPORTED: c_int = 2;
pub const TLS_MODEL_GLOBAL_DYNAMIC: c_int = 1;

pub const UNARY_OP_MINUS: c_int = 0;
pub const UNARY_OP_LOGICAL_NEGATE: c_int = 2;

pub const BINARY_OP_PLUS: c_int = 0;
pub const BINARY_OP_MINUS: c_int = 1;
pub const BINARY_OP_MULT: c_int = 2;
pub const BINARY_OP_DIVIDE: c_int = 3;
pub const BINARY_OP_LOGICAL_AND: c_int = 8;
pub const BINARY_OP_LOGICAL_OR: c_int = 9;

pub const COMPARISON_EQ: c_int = 0;
pub const COMPARISON_NE: c_int = 1;
pub const COMPARISON_LT: c_int = 2;
pub const COMPARISON_LE: c_int = 3;
pub const COMPARISON_GT: c_int = 4;
pub const COMPARISON_GE: c_int = 5;

pub const FN_ATTRIBUTE_RETURNS_TWICE: c_int = 8;

extern "C" {
    pub fn gcc_jit_lvalue_set_link_section(lvalue: *mut gcc_jit_lvalue, section_name: *const c_char);
    pub fn gcc_jit_context_acquire() -> *mut gcc_jit_context;
    pub fn gcc_jit_context_release(ctxt: *mut gcc_jit_context);
    pub fn gcc_jit_context_set_str_option(ctxt: *mut gcc_jit_context, opt: c_int, value: *const c_char);
    pub fn gcc_jit_context_set_int_option(ctxt: *mut gcc_jit_context, opt: c_int, value: c_int);
    pub fn gcc_jit_context_set_bool_option(ctxt: *mut gcc_jit_context, opt: c_int, value: c_int);
    pub fn gcc_jit_context_set_bool_allow_unreachable_blocks(ctxt: *mut gcc_jit_context, value: c_int);
    pub fn gcc_jit_context_add_command_line_option(ctxt: *mut gcc_jit_context, optname: *const c_char);
    pub fn gcc_jit_context_compile_to_file(ctxt: *mut gcc_jit_context, kind: c_int, path: *const c_char);
    pub fn gcc_jit_context_compile(ctxt: *mut gcc_jit_context) -> *mut gcc_jit_result;
    pub fn gcc_jit_context_get_first_error(ctxt: *mut gcc_jit_context) -> *const c_char;
    pub fn gcc_jit_result_get_code(result: *mut gcc_jit_result, name: *const c_char) -> *mut c_void;
    pub fn gcc_jit_result_release(result: *mut gcc_jit_result);

    pub fn gcc_jit_context_new_location(
        ctxt: *mut gcc_jit_context,
        filename: *const c_char,
        line: c_int,
        column: c_int,
    ) -> *mut gcc_jit_location;

    pub fn gcc_jit_context_get_type(ctxt: *mut gcc_jit_context, kind: c_int) -> *mut gcc_jit_type;
    pub fn gcc_jit_type_get_pointer(t: *mut gcc_jit_type) -> *mut gcc_jit_type;
    pub fn gcc_jit_type_get_volatile(t: *mut gcc_jit_type) -> *mut gcc_jit_type;
    pub fn gcc_jit_type_get_aligned(t: *mut gcc_jit_type, alignment_in_bytes: usize) -> *mut gcc_jit_type;
    pub fn gcc_jit_context_new_array_type(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        element_type: *mut gcc_jit_type,
        num_elements: c_int,
    ) -> *mut gcc_jit_type;
    pub fn gcc_jit_context_new_field(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        t: *mut gcc_jit_type,
        name: *const c_char,
    ) -> *mut gcc_jit_field;
    pub fn gcc_jit_context_new_struct_type(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        name: *const c_char,
        num_fields: c_int,
        fields: *mut *mut gcc_jit_field,
    ) -> *mut gcc_jit_struct;
    pub fn gcc_jit_context_new_opaque_struct(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        name: *const c_char,
    ) -> *mut gcc_jit_struct;
    pub fn gcc_jit_struct_set_fields(
        s: *mut gcc_jit_struct,
        loc: *mut gcc_jit_location,
        num_fields: c_int,
        fields: *mut *mut gcc_jit_field,
    );
    pub fn gcc_jit_struct_as_type(s: *mut gcc_jit_struct) -> *mut gcc_jit_type;
    pub fn gcc_jit_context_new_function_ptr_type(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        return_type: *mut gcc_jit_type,
        num_params: c_int,
        param_types: *mut *mut gcc_jit_type,
        is_variadic: c_int,
    ) -> *mut gcc_jit_type;

    pub fn gcc_jit_context_new_param(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        t: *mut gcc_jit_type,
        name: *const c_char,
    ) -> *mut gcc_jit_param;
    pub fn gcc_jit_param_as_rvalue(p: *mut gcc_jit_param) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_param_as_lvalue(p: *mut gcc_jit_param) -> *mut gcc_jit_lvalue;

    pub fn gcc_jit_context_new_function(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        kind: c_int,
        return_type: *mut gcc_jit_type,
        name: *const c_char,
        num_params: c_int,
        params: *mut *mut gcc_jit_param,
        is_variadic: c_int,
    ) -> *mut gcc_jit_function;
    pub fn gcc_jit_context_get_builtin_function(ctxt: *mut gcc_jit_context, name: *const c_char) -> *mut gcc_jit_function;
    pub fn gcc_jit_function_get_param(f: *mut gcc_jit_function, index: c_int) -> *mut gcc_jit_param;
    pub fn gcc_jit_function_new_local(
        f: *mut gcc_jit_function,
        loc: *mut gcc_jit_location,
        t: *mut gcc_jit_type,
        name: *const c_char,
    ) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_function_new_block(f: *mut gcc_jit_function, name: *const c_char) -> *mut gcc_jit_block;
    pub fn gcc_jit_function_get_address(f: *mut gcc_jit_function, loc: *mut gcc_jit_location) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_function_add_attribute(f: *mut gcc_jit_function, attribute: c_int);

    pub fn gcc_jit_context_new_global(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        kind: c_int,
        t: *mut gcc_jit_type,
        name: *const c_char,
    ) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_global_set_initializer(global: *mut gcc_jit_lvalue, blob: *const c_void, num_bytes: usize) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_global_set_initializer_rvalue(global: *mut gcc_jit_lvalue, init: *mut gcc_jit_rvalue) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_lvalue_set_tls_model(l: *mut gcc_jit_lvalue, model: c_int);
    pub fn gcc_jit_lvalue_as_rvalue(l: *mut gcc_jit_lvalue) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_lvalue_get_address(l: *mut gcc_jit_lvalue, loc: *mut gcc_jit_location) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_lvalue_access_field(
        s: *mut gcc_jit_lvalue,
        loc: *mut gcc_jit_location,
        field: *mut gcc_jit_field,
    ) -> *mut gcc_jit_lvalue;

    pub fn gcc_jit_context_new_rvalue_from_int(ctxt: *mut gcc_jit_context, t: *mut gcc_jit_type, value: c_int) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_rvalue_from_long(ctxt: *mut gcc_jit_context, t: *mut gcc_jit_type, value: c_long) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_rvalue_from_double(ctxt: *mut gcc_jit_context, t: *mut gcc_jit_type, value: c_double) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_null(ctxt: *mut gcc_jit_context, pointer_type: *mut gcc_jit_type) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_string_literal(ctxt: *mut gcc_jit_context, value: *const c_char) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_unary_op(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        op: c_int,
        result_type: *mut gcc_jit_type,
        rvalue: *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_binary_op(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        op: c_int,
        result_type: *mut gcc_jit_type,
        a: *mut gcc_jit_rvalue,
        b: *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_comparison(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        op: c_int,
        a: *mut gcc_jit_rvalue,
        b: *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_call(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        func: *mut gcc_jit_function,
        numargs: c_int,
        args: *mut *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_call_through_ptr(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        fn_ptr: *mut gcc_jit_rvalue,
        numargs: c_int,
        args: *mut *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_cast(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        rvalue: *mut gcc_jit_rvalue,
        t: *mut gcc_jit_type,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_array_access(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        ptr: *mut gcc_jit_rvalue,
        index: *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_rvalue_dereference_field(
        ptr: *mut gcc_jit_rvalue,
        loc: *mut gcc_jit_location,
        field: *mut gcc_jit_field,
    ) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_rvalue_access_field(
        s: *mut gcc_jit_rvalue,
        loc: *mut gcc_jit_location,
        field: *mut gcc_jit_field,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_rvalue_dereference(rvalue: *mut gcc_jit_rvalue, loc: *mut gcc_jit_location) -> *mut gcc_jit_lvalue;
    pub fn gcc_jit_context_new_struct_constructor(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        t: *mut gcc_jit_type,
        num_values: usize,
        fields: *mut *mut gcc_jit_field,
        values: *mut *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_array_constructor(
        ctxt: *mut gcc_jit_context,
        loc: *mut gcc_jit_location,
        t: *mut gcc_jit_type,
        num_values: usize,
        values: *mut *mut gcc_jit_rvalue,
    ) -> *mut gcc_jit_rvalue;
    pub fn gcc_jit_context_new_sizeof(ctxt: *mut gcc_jit_context, t: *mut gcc_jit_type) -> *mut gcc_jit_rvalue;

    pub fn gcc_jit_block_add_eval(block: *mut gcc_jit_block, loc: *mut gcc_jit_location, rvalue: *mut gcc_jit_rvalue);
    pub fn gcc_jit_block_add_assignment(
        block: *mut gcc_jit_block,
        loc: *mut gcc_jit_location,
        lvalue: *mut gcc_jit_lvalue,
        rvalue: *mut gcc_jit_rvalue,
    );
    pub fn gcc_jit_block_end_with_conditional(
        block: *mut gcc_jit_block,
        loc: *mut gcc_jit_location,
        boolval: *mut gcc_jit_rvalue,
        on_true: *mut gcc_jit_block,
        on_false: *mut gcc_jit_block,
    );
    pub fn gcc_jit_block_end_with_jump(block: *mut gcc_jit_block, loc: *mut gcc_jit_location, target: *mut gcc_jit_block);
    pub fn gcc_jit_block_end_with_return(block: *mut gcc_jit_block, loc: *mut gcc_jit_location, rvalue: *mut gcc_jit_rvalue);
    pub fn gcc_jit_block_end_with_void_return(block: *mut gcc_jit_block, loc: *mut gcc_jit_location);
    pub fn gcc_jit_block_end_with_switch(
        block: *mut gcc_jit_block,
        loc: *mut gcc_jit_location,
        expr: *mut gcc_jit_rvalue,
        default_block: *mut gcc_jit_block,
        num_cases: c_int,
        cases: *mut *mut gcc_jit_case,
    );
    pub fn gcc_jit_context_new_case(
        ctxt: *mut gcc_jit_context,
        min_value: *mut gcc_jit_rvalue,
        max_value: *mut gcc_jit_rvalue,
        dest_block: *mut gcc_jit_block,
    ) -> *mut gcc_jit_case;
}
