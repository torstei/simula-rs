//! Scopes, class prefix chains, parameter modes, qualification and type
//! checking: from the AST to the checked HIR.

pub mod builtins;
mod check;
pub mod hir;

pub use check::{check, LoadedModule, Loader, Source, ENVIRONMENT};
