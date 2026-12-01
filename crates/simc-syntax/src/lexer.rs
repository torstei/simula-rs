//! The lexer.  Identifiers and keywords are case-insensitive and held in
//! lower case; comments (`comment ...;`, `! ...;` and the text after `end`)
//! are dropped here.

use crate::diag::{Diagnostic, Diagnostics};
use crate::source::{SourceFile, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Kw(Kw),
    Int(i64),
    Real(f64),
    Char(u8),
    Text(Vec<u8>),
    Assign,    // :=
    RefAssign, // :-
    Colon,
    Semi,
    Comma,
    Dot,
    LParen,
    RParen,
    Plus,
    Minus,
    Star,
    Power, // **
    Slash,
    IntDiv, // //
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    RefEq, // ==
    RefNe, // =/=
    Amp,   // & (text concatenation)
    Eof,
}

macro_rules! keywords {
    ($($name:ident = $text:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Kw { $($name),* }

        impl Kw {
            pub fn from_word(s: &str) -> Option<Kw> {
                match s { $($text => Some(Kw::$name),)* _ => None }
            }

            pub fn as_str(self) -> &'static str {
                match self { $(Kw::$name => $text),* }
            }
        }
    };
}

keywords! {
    Activate = "activate", After = "after", And = "and", Array = "array", At = "at",
    Before = "before", Begin = "begin", Boolean = "boolean", Character = "character",
    Class = "class", Comment = "comment", Delay = "delay", Do = "do", Else = "else",
    End = "end", EqKw = "eq", Eqv = "eqv", External = "external", False = "false",
    For = "for", GeKw = "ge", Goto = "goto", GtKw = "gt", Hidden = "hidden", If = "if",
    Imp = "imp", In = "in", Inner = "inner", Inspect = "inspect", Integer = "integer",
    Is = "is", Label = "label", LeKw = "le", Long = "long", LtKw = "lt", Name = "name",
    NeKw = "ne", New = "new", None = "none", Not = "not", Notext = "notext", Or = "or",
    Otherwise = "otherwise", Prior = "prior", Procedure = "procedure",
    Protected = "protected", Qua = "qua", Reactivate = "reactivate", Real = "real",
    Ref = "ref", Short = "short", Step = "step", Switch = "switch", Text = "text",
    Then = "then", This = "this", True = "true", Until = "until", Value = "value",
    Virtual = "virtual", When = "when", While = "while",
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub fn lex(file: &SourceFile) -> Result<Vec<Token>, Diagnostics> {
    let mut lx = Lexer { src: &file.text, base: file.base as usize, pos: 0, out: Vec::new(), diags: Diagnostics::default() };
    lx.run();
    if lx.diags.is_empty() {
        Ok(lx.out)
    } else {
        Err(lx.diags)
    }
}

struct Lexer<'a> {
    src: &'a [u8],
    base: usize,
    pos: usize,
    out: Vec<Token>,
    diags: Diagnostics,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl<'a> Lexer<'a> {
    fn peek(&self, k: usize) -> u8 {
        self.src.get(self.pos + k).copied().unwrap_or(0)
    }

    fn push(&mut self, tok: Tok, start: usize) {
        self.out.push(Token { tok, span: Span::new(self.base + start, self.base + self.pos) });
    }

    fn error(&mut self, start: usize, msg: impl Into<String>) {
        self.diags.push(Diagnostic::error(Span::new(self.base + start, self.base + self.pos.max(start + 1)), msg));
    }

    fn skip_space(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    /// A line starting with `%`: a comment when a space or the end of the
    /// line follows, as in cim; cim's other directives are not supported.
    fn directive(&mut self, start: usize) {
        let end = self.src[start..].iter().position(|&b| b == b'\n').map_or(self.src.len(), |p| start + p);
        let next = self.peek(1);
        self.pos = end;
        if !(next == b'\n' || next == 0 || next.is_ascii_whitespace()) {
            let word: String = self.src[start..end].iter().take_while(|b| !b.is_ascii_whitespace()).map(|&b| b as char).collect();
            self.error(start, format!("the directive {} is not supported", word));
        }
    }

    /// Skips to just after the next `;`.
    fn skip_to_semicolon(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos] != b';' {
            self.pos += 1;
        }
        if self.pos < self.src.len() {
            self.pos += 1;
        }
    }

    /// Skips the comment after `end`: everything up to `;`, `end`, `else`,
    /// `when`, `otherwise` or end of file.
    fn skip_end_comment(&mut self) {
        loop {
            while self.pos < self.src.len()
                && !is_ident_start(self.src[self.pos])
                && self.src[self.pos] != b';'
            {
                self.pos += 1;
            }
            if self.pos >= self.src.len() || self.src[self.pos] == b';' {
                return;
            }
            let start = self.pos;
            while self.pos < self.src.len() && is_ident_char(self.src[self.pos]) {
                self.pos += 1;
            }
            let word = String::from_utf8_lossy(&self.src[start..self.pos]).to_ascii_lowercase();
            if matches!(word.as_str(), "end" | "else" | "when" | "otherwise") {
                self.pos = start;
                return;
            }
        }
    }

    fn run(&mut self) {
        loop {
            self.skip_space();
            if self.pos >= self.src.len() {
                self.push(Tok::Eof, self.pos);
                return;
            }
            let start = self.pos;
            let b = self.src[self.pos];
            if is_ident_start(b) {
                while self.pos < self.src.len() && is_ident_char(self.src[self.pos]) {
                    self.pos += 1;
                }
                let word = String::from_utf8_lossy(&self.src[start..self.pos]).to_ascii_lowercase();
                match Kw::from_word(&word) {
                    Some(Kw::Comment) => self.skip_to_semicolon(),
                    Some(Kw::End) => {
                        self.push(Tok::Kw(Kw::End), start);
                        self.skip_end_comment();
                    }
                    Some(kw) => self.push(Tok::Kw(kw), start),
                    None => self.push(Tok::Ident(word), start),
                }
                continue;
            }
            if b.is_ascii_digit() || (b == b'.' && self.peek(1).is_ascii_digit()) || self.exponent_at(0) {
                self.number(start);
                continue;
            }
            match b {
                b'"' => self.string(start),
                b'\'' => self.character(start),
                b'!' => self.skip_to_semicolon(),
                b'%' if start == 0 || self.src[start - 1] == b'\n' => self.directive(start),
                _ => self.operator(start),
            }
        }
    }

    fn digits(&mut self) -> &'a [u8] {
        let start = self.pos;
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        &self.src[start..self.pos]
    }

    /// An exponent part at `pos + i`: `&` or `&&`, a sign perhaps, and a
    /// digit.
    fn exponent_at(&self, i: usize) -> bool {
        if self.peek(i) != b'&' {
            return false;
        }
        let k = if self.peek(i + 1) == b'&' { i + 2 } else { i + 1 };
        let k = if matches!(self.peek(k), b'+' | b'-') { k + 1 } else { k };
        self.peek(k).is_ascii_digit()
    }

    fn number(&mut self, start: usize) {
        let int_part = self.digits();
        // Radix notation: 16R1F, 8R777, 2R1011.
        if !int_part.is_empty() && (self.peek(0) == b'R' || self.peek(0) == b'r') && self.peek(1).is_ascii_alphanumeric() {
            let radix: u32 = std::str::from_utf8(int_part).unwrap().parse().unwrap_or(0);
            self.pos += 1;
            let dstart = self.pos;
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_alphanumeric() {
                self.pos += 1;
            }
            let digits = std::str::from_utf8(&self.src[dstart..self.pos]).unwrap();
            match (matches!(radix, 2 | 4 | 8 | 16)).then(|| u64::from_str_radix(digits, radix).ok()).flatten() {
                Some(v) => self.push(Tok::Int(v as i64), start),
                None => self.error(start, "invalid radix number"),
            }
            return;
        }
        let mut is_real = false;
        let mut text = String::from_utf8_lossy(int_part).into_owned();
        if self.peek(0) == b'.' && self.peek(1).is_ascii_digit() {
            self.pos += 1;
            is_real = true;
            text.push('.');
            text.push_str(std::str::from_utf8(self.digits()).unwrap());
        }
        if self.exponent_at(0) {
            let k = if self.peek(1) == b'&' { 2 } else { 1 };
            let sign = self.peek(k);
            let has_sign = sign == b'+' || sign == b'-';
            self.pos += k;
            is_real = true;
            text.push('e');
            if has_sign {
                text.push(sign as char);
                self.pos += 1;
            }
            text.push_str(std::str::from_utf8(self.digits()).unwrap());
        }
        // A number with no digits before its exponent part is 1 times a
        // power of ten (1.5).
        if text.starts_with('.') {
            text.insert(0, '0');
        } else if text.starts_with('e') {
            text.insert(0, '1');
        }
        if is_ident_char(self.peek(0)) {
            self.error(start, "malformed number");
            return;
        }
        if is_real {
            match text.parse::<f64>() {
                Ok(v) => self.push(Tok::Real(v), start),
                Err(_) => self.error(start, "malformed real number"),
            }
        } else {
            match text.parse::<i64>() {
                Ok(v) => self.push(Tok::Int(v), start),
                Err(_) => self.error(start, "integer constant too large"),
            }
        }
    }

    /// Reads `!ddd!` (an ISO code) if present at the current position.
    fn iso_code(&mut self) -> Option<u8> {
        if self.peek(0) != b'!' {
            return None;
        }
        let mut k = 1;
        while self.peek(k).is_ascii_digit() && k <= 3 {
            k += 1;
        }
        if k > 1 && self.peek(k) == b'!' {
            let code: u32 = std::str::from_utf8(&self.src[self.pos + 1..self.pos + k]).unwrap().parse().unwrap();
            if code < 256 {
                self.pos += k + 1;
                return Some(code as u8);
            }
        }
        None
    }

    fn string(&mut self, start: usize) {
        let mut value = Vec::new();
        loop {
            // At an opening quote.
            self.pos += 1;
            loop {
                if self.pos >= self.src.len() || self.src[self.pos] == b'\n' {
                    self.error(start, "unterminated text constant");
                    return;
                }
                let b = self.src[self.pos];
                if b == b'"' {
                    if self.peek(1) == b'"' {
                        value.push(b'"');
                        self.pos += 2;
                        continue;
                    }
                    self.pos += 1;
                    break;
                }
                if let Some(c) = self.iso_code() {
                    value.push(c);
                    continue;
                }
                value.push(b);
                self.pos += 1;
            }
            // Text constants separated only by blanks are joined.
            let save = self.pos;
            self.skip_space();
            if self.peek(0) != b'"' {
                self.pos = save;
                break;
            }
        }
        self.push(Tok::Text(value), start);
    }

    fn character(&mut self, start: usize) {
        self.pos += 1;
        let c = match self.iso_code() {
            Some(c) => c,
            None => {
                let c = self.peek(0);
                self.pos += 1;
                c
            }
        };
        if self.peek(0) != b'\'' {
            self.error(start, "malformed character constant");
            return;
        }
        self.pos += 1;
        self.push(Tok::Char(c), start);
    }

    fn operator(&mut self, start: usize) {
        let (tok, len) = match (self.peek(0), self.peek(1), self.peek(2)) {
            (b':', b'=', _) => (Tok::Assign, 2),
            (b':', b'-', _) => (Tok::RefAssign, 2),
            (b':', _, _) => (Tok::Colon, 1),
            (b';', _, _) => (Tok::Semi, 1),
            (b',', _, _) => (Tok::Comma, 1),
            (b'.', _, _) => (Tok::Dot, 1),
            (b'(', _, _) => (Tok::LParen, 1),
            (b')', _, _) => (Tok::RParen, 1),
            (b'[', _, _) => (Tok::LParen, 1),
            (b']', _, _) => (Tok::RParen, 1),
            (b'+', _, _) => (Tok::Plus, 1),
            (b'-', _, _) => (Tok::Minus, 1),
            (b'*', b'*', _) => (Tok::Power, 2),
            (b'*', _, _) => (Tok::Star, 1),
            (b'/', b'/', _) => (Tok::IntDiv, 2),
            (b'/', _, _) => (Tok::Slash, 1),
            (b'=', b'/', b'=') => (Tok::RefNe, 3),
            (b'=', b'=', _) => (Tok::RefEq, 2),
            (b'=', _, _) => (Tok::Eq, 1),
            (b'<', b'>', _) => (Tok::Ne, 2),
            (b'<', b'=', _) => (Tok::Le, 2),
            (b'<', _, _) => (Tok::Lt, 1),
            (b'>', b'=', _) => (Tok::Ge, 2),
            (b'>', _, _) => (Tok::Gt, 1),
            (b'\\', b'=', _) => (Tok::Ne, 2),
            (b'&', _, _) => (Tok::Amp, 1),
            _ => {
                self.pos += 1;
                let b = self.src[start];
                self.error(start, format!("unexpected character '{}'", b as char));
                return;
            }
        };
        self.pos += len;
        self.push(tok, start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        lex(&SourceFile::new("t", src.as_bytes().to_vec())).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn keywords_are_case_insensitive() {
        assert_eq!(toks("BEGIN End"), vec![Tok::Kw(Kw::Begin), Tok::Kw(Kw::End), Tok::Eof]);
    }

    #[test]
    fn comments() {
        assert_eq!(
            toks("comment hello; x ! there; y end this is gone; z"),
            vec![
                Tok::Ident("x".into()),
                Tok::Ident("y".into()),
                Tok::Kw(Kw::End),
                Tok::Semi,
                Tok::Ident("z".into()),
                Tok::Eof
            ]
        );
        assert_eq!(toks("end foo else"), vec![Tok::Kw(Kw::End), Tok::Kw(Kw::Else), Tok::Eof]);
    }

    #[test]
    fn numbers() {
        assert_eq!(toks("12 1.5 .5 1&3 2&-1 16RFF &3 &&-2 &+1 2&&4"), vec![
            Tok::Int(12),
            Tok::Real(1.5),
            Tok::Real(0.5),
            Tok::Real(1000.0),
            Tok::Real(0.2),
            Tok::Int(255),
            Tok::Real(1000.0),
            Tok::Real(0.01),
            Tok::Real(10.0),
            Tok::Real(20000.0),
            Tok::Eof
        ]);
    }

    #[test]
    fn texts_and_characters() {
        assert_eq!(toks(r#""a""b" "c" 'x' '!65!'"#), vec![
            Tok::Text(b"a\"bc".to_vec()),
            Tok::Char(b'x'),
            Tok::Char(b'A'),
            Tok::Eof
        ]);
    }

    #[test]
    fn operators() {
        assert_eq!(toks(":= :- == =/= <> ** //"), vec![
            Tok::Assign,
            Tok::RefAssign,
            Tok::RefEq,
            Tok::RefNe,
            Tok::Ne,
            Tok::Power,
            Tok::IntDiv,
            Tok::Eof
        ]);
    }
}
