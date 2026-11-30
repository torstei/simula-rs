//! Lexer, parser and abstract syntax tree for Simula 67 (the 1986 standard).

pub mod ast;
pub mod diag;
pub mod lexer;
pub mod parser;
pub mod source;

pub use diag::{Diagnostic, Diagnostics};
pub use source::{SourceFile, Span};

/// Parses a whole source file into a program.
pub fn parse(file: &SourceFile) -> Result<ast::Program, Diagnostics> {
    let tokens = lexer::lex(file)?;
    parser::Parser::new(file, tokens).parse_program()
}

/// Parses a source file holding a program or a module.
pub fn parse_unit(file: &SourceFile) -> Result<ast::Unit, Diagnostics> {
    let tokens = lexer::lex(file)?;
    parser::Parser::new(file, tokens).parse_unit()
}
