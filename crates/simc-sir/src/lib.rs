//! The intermediate form (SIR), the lowering into it from the checked HIR,
//! and a readable dump for golden tests.

mod lower;
pub mod print;
pub mod sir;

pub use lower::lower;
pub use sir::*;
