//! The standard procedures known to the checker: the system procedures,
//! the text attributes, and what the file classes of the environment
//! (runtime/environment.sim) call in the runtime.  The procedures of
//! `sysin` and `sysout` are those files' attributes.

use crate::hir::Ty;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Builtin {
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
    AddEpsilon,
    SubEpsilon,
    LowTen,
    DecimalMark,
    CoTan,
    ArcSin,
    ArcCos,
    ArcTan2,
    SinH,
    CosH,
    TanH,
    /// The line of the call.
    SourceLine,
    MaxRank,
    MaxInt,
    MinInt,
    MaxReal,
    MinReal,
    MaxLongReal,
    MinLongReal,
    SimulaId,
    DateTime,
    CpuTime,
    ClockTime,
    // Random drawing (9.9); the stream variable comes last.
    Draw,
    RandInt,
    Uniform,
    Normal,
    NegExp,
    Poisson,
    Erlang,
    Discrete,
    Linear,
    HistD,
    HistO,
    /// The checker supplies the object: the one `detach` is an attribute of.
    Detach,
    Resume,
    Call,
    /// cim's: the number of command-line words, the program's name
    /// included, and the address of the C argument vector.
    Argc,
    Argv,
    /// The runtime's copies of the command line and the environment, for
    /// the sysenv module.
    SysEnvArgument,
    SysEnvCount,
    SysEnvName,
    SysEnvValue,
    /// The system files: objects of the environment's infile and
    /// printfile, typed by the checker.
    SysIn,
    SysOut,
    // The runtime's file operations, for the environment's file classes;
    // those taking an image take it by address.
    FileStd,
    FileOpen,
    FileClose,
    FileSetAccess,
    FilePaging,
    FileLine,
    FilePage,
    FileEject,
    FileCheckpoint,
    FileLocate,
    FileLocation,
    FileLastLoc,
    FileMaxLoc,
    FileDeleteImage,
    FileLock,
    FileUnlock,
    FileLocked,
    FileInByte,
    FileOutByte,
    FileInBytes,
    FileOutBytes,
    FileInFrac,
    FileOutFrac,
    FileInRecord,
    FileOutRecord,
    FileOutImage,
    FileBreakOutImage,
    FileOutChar,
    FileOutText,
    FileOutInt,
    FileOutFix,
    FileOutReal,
    FileInImage,
    FileEndFile,
    FileInChar,
    FileLastItem,
    FileInInt,
    FileInReal,
    FileInText,
    SetSysFiles,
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
    TGetFrac,
    TPutFrac,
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
    /// A one-dimensional real array.
    RealArray,
    /// The integer variable of a random stream, passed by address.
    Stream,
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
            "addepsilon" => AddEpsilon,
            "subepsilon" => SubEpsilon,
            "lowten" => LowTen,
            "decimalmark" => DecimalMark,
            "cotan" => CoTan,
            "arcsin" => ArcSin,
            "arccos" => ArcCos,
            "arctan2" => ArcTan2,
            "sinh" => SinH,
            "cosh" => CosH,
            "tanh" => TanH,
            "sourceline" => SourceLine,
            "maxrank" => MaxRank,
            "maxint" => MaxInt,
            "minint" => MinInt,
            "maxreal" => MaxReal,
            "minreal" => MinReal,
            "maxlongreal" => MaxLongReal,
            "minlongreal" => MinLongReal,
            "simulaid" => SimulaId,
            "datetime" => DateTime,
            "cputime" => CpuTime,
            "clocktime" => ClockTime,
            "draw" => Draw,
            "randint" => RandInt,
            "uniform" => Uniform,
            "normal" => Normal,
            "negexp" => NegExp,
            "poisson" => Poisson,
            "erlang" => Erlang,
            "discrete" => Discrete,
            "linear" => Linear,
            "histd" => HistD,
            "histo" => HistO,
            "argc" => Argc,
            "argv" => Argv,
            "sysenv__argument" => SysEnvArgument,
            "sysenv__envcount" => SysEnvCount,
            "sysenv__envname" => SysEnvName,
            "sysenv__envvalue" => SysEnvValue,
            "sysin" => SysIn,
            "sysout" => SysOut,
            "simenv__filestd" => FileStd,
            "simenv__fileopen" => FileOpen,
            "simenv__fileclose" => FileClose,
            "simenv__setaccess" => FileSetAccess,
            "simenv__paging" => FilePaging,
            "simenv__line" => FileLine,
            "simenv__page" => FilePage,
            "simenv__eject" => FileEject,
            "simenv__checkpoint" => FileCheckpoint,
            "simenv__locate" => FileLocate,
            "simenv__location" => FileLocation,
            "simenv__lastloc" => FileLastLoc,
            "simenv__maxloc" => FileMaxLoc,
            "simenv__deleteimage" => FileDeleteImage,
            "simenv__lock" => FileLock,
            "simenv__unlock" => FileUnlock,
            "simenv__locked" => FileLocked,
            "simenv__inbyte" => FileInByte,
            "simenv__outbyte" => FileOutByte,
            "simenv__inbytes" => FileInBytes,
            "simenv__outbytes" => FileOutBytes,
            "simenv__infrac" => FileInFrac,
            "simenv__outfrac" => FileOutFrac,
            "simenv__inrecord" => FileInRecord,
            "simenv__outrecord" => FileOutRecord,
            "simenv__outimage" => FileOutImage,
            "simenv__breakoutimage" => FileBreakOutImage,
            "simenv__outchar" => FileOutChar,
            "simenv__outtext" => FileOutText,
            "simenv__outint" => FileOutInt,
            "simenv__outfix" => FileOutFix,
            "simenv__outreal" => FileOutReal,
            "simenv__inimage" => FileInImage,
            "simenv__endfile" => FileEndFile,
            "simenv__inchar" => FileInChar,
            "simenv__lastitem" => FileLastItem,
            "simenv__inint" => FileInInt,
            "simenv__inreal" => FileInReal,
            "simenv__intext" => FileInText,
            "simenv__setsysfiles" => SetSysFiles,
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
            "getfrac" => TGetFrac,
            "putfrac" => TPutFrac,
            _ => return None,
        })
    }

    /// Parameter types (for text attributes, after the text itself) and
    /// result type.
    pub fn signature(self) -> (&'static [P], P) {
        match self {
            Blanks => (&[I], X),
            Copy | Upcase | Lowcase => (&[X], X),
            Abs => (&[Arith], Arith),
            Sign => (&[Arith], I),
            Entier => (&[R], I),
            Mod | Rem => (&[I, I], I),
            Sqrt | Sin | Cos | Tan | ArcTan | Exp | Ln | Log10 => (&[R], R),
            CoTan | ArcSin | ArcCos | SinH | CosH | TanH | AddEpsilon | SubEpsilon => (&[R], R),
            ArcTan2 => (&[R, R], R),
            LowTen | DecimalMark => (&[C], C),
            SourceLine | MaxRank | MaxInt | MinInt => (&[], I),
            MaxReal | MinReal | MaxLongReal | MinLongReal | CpuTime | ClockTime => (&[], R),
            SimulaId | DateTime => (&[], X),
            Draw => (&[R, Stream], B),
            RandInt => (&[I, I, Stream], I),
            Uniform | Normal | Erlang => (&[R, R, Stream], R),
            NegExp => (&[R, Stream], R),
            Poisson => (&[R, Stream], I),
            Discrete | HistD => (&[RealArray, Stream], I),
            Linear => (&[RealArray, RealArray, Stream], R),
            HistO => (&[RealArray, RealArray, R, R], V),
            Max | Min => (&[Arith, Arith], Arith),
            Char | IsoChar => (&[I], C),
            Rank | IsoRank => (&[C], I),
            Letter | Digit => (&[C], B),
            Error => (&[X], V),
            LowerBound | UpperBound => (&[AnyArray, I], I),
            TLength | TPos | TStart | TGetInt | TGetFrac => (&[], I),
            TPutFrac => (&[I, I], V),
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
            Argc | Argv | SysEnvCount => (&[], I),
            SysEnvArgument | SysEnvName | SysEnvValue => (&[I], X),
            SysIn | SysOut => (&[], V),
            FileStd => (&[I], I),
            FileOpen => (&[X, I, I, I], I),
            FileClose => (&[I, I], B),
            FileSetAccess => (&[I, I, X], I),
            FilePaging => (&[I, I, I], V),
            FileLine | FilePage => (&[I], I),
            FileEject | FileLocate | FileOutByte => (&[I, I], V),
            FileLocation | FileLastLoc | FileMaxLoc | FileInByte => (&[I], I),
            FileInBytes => (&[I, X], X),
            FileOutBytes => (&[I, X], V),
            FileInFrac => (&[X, I], I),
            FileOutFrac => (&[X, I, I, I, I], V),
            FileInRecord => (&[X, I], B),
            FileOutRecord => (&[X, I], V),
            FileCheckpoint | FileDeleteImage | FileUnlock | FileLocked => (&[I], B),
            FileLock => (&[I, R, I, I], I),
            FileOutImage | FileBreakOutImage | FileInImage => (&[X, I], V),
            FileOutChar => (&[X, I, C], V),
            FileOutText => (&[X, I, X], V),
            FileOutInt => (&[X, I, I, I], V),
            FileOutFix | FileOutReal => (&[X, I, R, I, I], V),
            FileEndFile => (&[I], B),
            FileInChar => (&[X, I], C),
            FileLastItem => (&[X, I], B),
            FileInInt => (&[X, I], I),
            FileInReal => (&[X, I], R),
            FileInText => (&[X, I, I], X),
            SetSysFiles => (&[AnyRef, AnyRef], V),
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
                | TGetFrac
                | TPutFrac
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
                | AddEpsilon
                | SubEpsilon
                | CoTan
                | ArcSin
                | ArcCos
                | ArcTan2
                | SinH
                | CosH
                | TanH
                | SourceLine
                | MaxRank
                | MaxInt
                | MinInt
                | MaxReal
                | MinReal
                | MaxLongReal
                | MinLongReal
        )
    }
}
