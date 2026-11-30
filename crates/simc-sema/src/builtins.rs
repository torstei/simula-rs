//! The standard procedures known to the checker: the system procedures,
//! the procedures of `sysin` and `sysout` (visible as if the program were
//! inside `inspect sysin do inspect sysout do`), and the text attributes.

use crate::hir::Ty;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Builtin {
    OutInt,
    OutReal,
    OutFix,
    OutText,
    OutChar,
    OutImage,
    InImage,
    InInt,
    InReal,
    InChar,
    InText,
    LastItem,
    Blanks,
    Copy,
    Abs,
    Sign,
    Entier,
    Mod,
    Rem,
    Sqrt,
    Sin,
    Cos,
    Tan,
    ArcTan,
    Exp,
    Ln,
    Log10,
    Max,
    Min,
    Char,
    Rank,
    IsoChar,
    IsoRank,
    Letter,
    Digit,
    Upcase,
    Lowcase,
    Error,
    LowerBound,
    UpperBound,
    /// The checker supplies the object: the innermost enclosing one.
    Detach,
    Resume,
    Call,
    /// cim's: the number of command-line words, the program's name
    /// included, and the address of the C argument vector.
    Argc,
    Argv,
    /// The command-line words as a text array from 0, the program's name
    /// first; and an environment variable's value, notext if unset.
    Arguments,
    GetEnv,
    // Text attributes; the first argument is the text.
    TLength,
    TPos,
    TSetPos,
    TMore,
    TGetChar,
    TPutChar,
    TSub,
    TStrip,
    TStart,
    TMain,
    TConstant,
    TPutInt,
    TPutFix,
    TPutReal,
    TGetInt,
    TGetReal,
}

/// A parameter or result type; `Arith` stands for integer or real, decided
/// by the actual arguments, and `AnyArray` for an array of any type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum P {
    T(Ty),
    Arith,
    AnyArray,
    /// A reference to an object of any class.
    AnyRef,
}

use Builtin::*;
use P::*;

const I: P = T(Ty::Int);
const R: P = T(Ty::Real);
const B: P = T(Ty::Bool);
const C: P = T(Ty::Char);
const X: P = T(Ty::Text);
const V: P = T(Ty::Void);

impl Builtin {
    pub fn global(name: &str) -> Option<Builtin> {
        Some(match name {
            "outint" => OutInt,
            "outreal" => OutReal,
            "outfix" => OutFix,
            "outtext" => OutText,
            "outchar" => OutChar,
            "outimage" => OutImage,
            "inimage" => InImage,
            "inint" => InInt,
            "inreal" => InReal,
            "inchar" => InChar,
            "intext" => InText,
            "lastitem" => LastItem,
            "blanks" => Blanks,
            "copy" => Copy,
            "abs" => Abs,
            "sign" => Sign,
            "entier" => Entier,
            "mod" => Mod,
            "rem" => Rem,
            "sqrt" => Sqrt,
            "sin" => Sin,
            "cos" => Cos,
            "tan" => Tan,
            "arctan" => ArcTan,
            "exp" => Exp,
            "ln" => Ln,
            "log10" => Log10,
            "max" => Max,
            "min" => Min,
            "char" => Char,
            "rank" => Rank,
            "isochar" => IsoChar,
            "isorank" => IsoRank,
            "letter" => Letter,
            "digit" => Digit,
            "upcase" => Upcase,
            "lowcase" => Lowcase,
            "error" => Error,
            "lowerbound" => LowerBound,
            "upperbound" => UpperBound,
            "detach" => Detach,
            "argc" => Argc,
            "argv" => Argv,
            "arguments" => Arguments,
            "getenv" => GetEnv,
            "resume" => Resume,
            "call" => Call,
            _ => return None,
        })
    }

    pub fn text_attr(name: &str) -> Option<Builtin> {
        Some(match name {
            "length" => TLength,
            "pos" => TPos,
            "setpos" => TSetPos,
            "more" => TMore,
            "getchar" => TGetChar,
            "putchar" => TPutChar,
            "sub" => TSub,
            "strip" => TStrip,
            "start" => TStart,
            "main" => TMain,
            "constant" => TConstant,
            "putint" => TPutInt,
            "putfix" => TPutFix,
            "putreal" => TPutReal,
            "getint" => TGetInt,
            "getreal" => TGetReal,
            _ => return None,
        })
    }

    /// Parameter types (for text attributes, after the text itself) and
    /// result type.
    pub fn signature(self) -> (&'static [P], P) {
        match self {
            OutInt => (&[I, I], V),
            OutReal | OutFix => (&[R, I, I], V),
            OutText => (&[X], V),
            OutChar => (&[C], V),
            OutImage | InImage => (&[], V),
            InInt => (&[], I),
            InReal => (&[], R),
            InChar => (&[], C),
            InText => (&[I], X),
            LastItem => (&[], B),
            Blanks => (&[I], X),
            Copy | Upcase | Lowcase => (&[X], X),
            Abs => (&[Arith], Arith),
            Sign => (&[Arith], I),
            Entier => (&[R], I),
            Mod | Rem => (&[I, I], I),
            Sqrt | Sin | Cos | Tan | ArcTan | Exp | Ln | Log10 => (&[R], R),
            Max | Min => (&[Arith, Arith], Arith),
            Char | IsoChar => (&[I], C),
            Rank | IsoRank => (&[C], I),
            Letter | Digit => (&[C], B),
            Error => (&[X], V),
            LowerBound | UpperBound => (&[AnyArray, I], I),
            TLength | TPos | TStart | TGetInt => (&[], I),
            TSetPos => (&[I], V),
            TMore | TConstant => (&[], B),
            TGetChar => (&[], C),
            TPutChar => (&[C], V),
            TSub => (&[I, I], X),
            TStrip | TMain => (&[], X),
            TPutInt => (&[I], V),
            TPutFix | TPutReal => (&[R, I], V),
            TGetReal => (&[], R),
            Detach => (&[], V),
            Argc | Argv => (&[], I),
            Arguments => (&[], T(Ty::Array(crate::hir::Elem::Text))),
            GetEnv => (&[X], X),
            Resume | Call => (&[AnyRef], V),
        }
    }

    pub fn is_text_attr(self) -> bool {
        matches!(
            self,
            TLength
                | TPos
                | TSetPos
                | TMore
                | TGetChar
                | TPutChar
                | TSub
                | TStrip
                | TStart
                | TMain
                | TConstant
                | TPutInt
                | TPutFix
                | TPutReal
                | TGetInt
                | TGetReal
        )
    }

    /// Pure procedures have no effects and read no state that another part
    /// of an expression could change, so they may be evaluated in any order.
    pub fn is_pure(self) -> bool {
        matches!(
            self,
            Blanks
                | Copy
                | Abs
                | Sign
                | Entier
                | Mod
                | Rem
                | Sqrt
                | Sin
                | Cos
                | Tan
                | ArcTan
                | Exp
                | Ln
                | Log10
                | Max
                | Min
                | Char
                | Rank
                | IsoChar
                | IsoRank
                | Letter
                | Digit
                | TLength
                | TStart
                | TMain
                | TConstant
                | TSub
                | TStrip
                | LowerBound
                | UpperBound
        )
    }
}
