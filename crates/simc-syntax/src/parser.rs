//! Hand-written recursive-descent parser.

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics};
use crate::lexer::{Kw, Tok, Token};
use crate::source::{SourceFile, Span};

pub struct Parser<'a> {
    #[allow(dead_code)]
    file: &'a SourceFile,
    toks: Vec<Token>,
    pos: usize,
}

type PResult<T> = Result<T, Diagnostic>;

impl<'a> Parser<'a> {
    pub fn new(file: &'a SourceFile, toks: Vec<Token>) -> Parser<'a> {
        Parser { file, toks, pos: 0 }
    }

    pub fn parse_program(&mut self) -> Result<Program, Diagnostics> {
        let block = self.program().map_err(Diagnostics::from)?;
        Ok(Program { block })
    }

    /// A program, possibly preceded by external declarations, or a module:
    /// class and procedure declarations with their external declarations.
    pub fn parse_unit(&mut self) -> Result<Unit, Diagnostics> {
        self.unit().map_err(Diagnostics::from)
    }

    fn unit(&mut self) -> PResult<Unit> {
        let mut externals = Vec::new();
        while self.is_kw(Kw::External) {
            externals.push(self.declaration()?);
            self.expect(&Tok::Semi, "';'")?;
        }
        let is_module = *self.peek() == Tok::Eof
            || self.at_export()
            || (self.starts_declaration() && !(matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Kw(Kw::Begin)));
        if !is_module {
            let mut block = self.program()?;
            externals.append(&mut block.decls);
            block.decls = externals;
            return Ok(Unit::Program(Program { block }));
        }
        let mut exported = vec![false; externals.len()];
        let mut decls = externals;
        while *self.peek() != Tok::Eof {
            let export = self.at_export();
            if export {
                self.bump();
            }
            if !self.starts_declaration() {
                return Err(self.unexpected("a class or procedure declaration"));
            }
            let d = self.declaration()?;
            if !matches!(d.kind, DeclKind::Class(_) | DeclKind::Proc(_) | DeclKind::External { .. } | DeclKind::ExternalC { .. }) {
                return Err(Diagnostic::error(d.span, "a module declares only classes and procedures"));
            }
            if export && !matches!(d.kind, DeclKind::Class(_) | DeclKind::Proc(_)) {
                return Err(Diagnostic::error(d.span, "only a class or procedure can be exported"));
            }
            decls.push(d);
            exported.push(export);
            if *self.peek() != Tok::Eof {
                self.expect(&Tok::Semi, "';'")?;
            }
            while self.eat(&Tok::Semi) {}
        }
        Ok(Unit::Module(Module { decls, exported }))
    }

    /// At `export` starting a declaration in a module: `export` followed by
    /// what starts a class or procedure declaration.
    fn at_export(&self) -> bool {
        *self.peek() == Tok::Ident("export".into())
            && (matches!(self.peek_at(1), Tok::Kw(Kw::Procedure | Kw::Class | Kw::External))
                || matches!(
                    self.peek_at(1),
                    Tok::Kw(Kw::Integer | Kw::Real | Kw::Boolean | Kw::Character | Kw::Text | Kw::Ref | Kw::Short | Kw::Long)
                )
                || (matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Kw(Kw::Class)))
    }

    fn program(&mut self) -> PResult<Block> {
        let stmt = self.statement()?;
        let block = match stmt.kind {
            StmtKind::Block(b) => b,
            _ => return Err(Diagnostic::error(stmt.span, "a program must be a block")),
        };
        while self.eat(&Tok::Semi) {}
        if *self.peek() != Tok::Eof {
            return Err(self.unexpected("end of program"));
        }
        Ok(block)
    }

    // ---- Token helpers ------------------------------------------------

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        let i = (self.pos + k).min(self.toks.len() - 1);
        &self.toks[i].tok
    }

    fn span(&self) -> Span {
        self.toks[self.pos].span
    }

    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    fn is_kw(&self, kw: Kw) -> bool {
        *self.peek() == Tok::Kw(kw)
    }

    fn eat_kw(&mut self, kw: Kw) -> bool {
        self.eat(&Tok::Kw(kw))
    }

    fn describe(t: &Tok) -> String {
        match t {
            Tok::Ident(s) => format!("identifier '{}'", s),
            Tok::Kw(k) => format!("'{}'", k.as_str()),
            Tok::Int(_) | Tok::Real(_) => "number".into(),
            Tok::Char(_) => "character constant".into(),
            Tok::Text(_) => "text constant".into(),
            Tok::Eof => "end of file".into(),
            Tok::Assign => "':='".into(),
            Tok::RefAssign => "':-'".into(),
            Tok::Semi => "';'".into(),
            Tok::Comma => "','".into(),
            Tok::LParen => "'('".into(),
            Tok::RParen => "')'".into(),
            other => format!("{:?}", other),
        }
    }

    fn unexpected(&self, wanted: &str) -> Diagnostic {
        Diagnostic::error(self.span(), format!("expected {}, found {}", wanted, Self::describe(self.peek())))
    }

    fn expect(&mut self, t: &Tok, what: &str) -> PResult<Span> {
        if self.peek() == t {
            Ok(self.bump().span)
        } else {
            Err(self.unexpected(what))
        }
    }

    fn expect_kw(&mut self, kw: Kw) -> PResult<Span> {
        self.expect(&Tok::Kw(kw), &format!("'{}'", kw.as_str()))
    }

    fn ident(&mut self) -> PResult<Ident> {
        match self.peek().clone() {
            Tok::Ident(name) => {
                let span = self.bump().span;
                Ok(Ident { name, span })
            }
            _ => Err(self.unexpected("identifier")),
        }
    }

    /// `name` or `name = "identification"`.
    fn external_item(&mut self) -> PResult<ExternalItem> {
        let name = self.ident()?;
        if !(self.eat(&Tok::Eq) || self.eat_kw(Kw::EqKw)) {
            return Ok(ExternalItem { name, identification: None });
        }
        let span = self.span();
        let Tok::Text(bytes) = self.peek().clone() else {
            return Err(Diagnostic::error(span, "expected a string identifying the module"));
        };
        self.bump();
        let text = String::from_utf8(bytes).map_err(|_| Diagnostic::error(span, "a module's identification must be UTF-8"))?;
        Ok(ExternalItem { name, identification: Some((text, span)) })
    }

    fn ident_list(&mut self) -> PResult<Vec<Ident>> {
        let mut v = vec![self.ident()?];
        while self.eat(&Tok::Comma) {
            v.push(self.ident()?);
        }
        Ok(v)
    }

    // ---- Blocks and declarations -------------------------------------

    /// Parses after `begin` up to and including `end`.
    fn block_body(&mut self, start: Span, prefix: Option<(Ident, Vec<Expr>)>) -> PResult<Block> {
        let mut decls = Vec::new();
        let mut stmts = Vec::new();
        loop {
            if self.eat_kw(Kw::End) {
                break;
            }
            if self.starts_declaration() {
                if !stmts.is_empty() {
                    return Err(Diagnostic::error(self.span(), "declarations must come before statements"));
                }
                decls.push(self.declaration()?);
            } else {
                stmts.push(self.statement()?);
            }
            if self.eat_kw(Kw::End) {
                break;
            }
            self.expect(&Tok::Semi, "';' or 'end'")?;
        }
        // A trailing empty statement before `end` carries no meaning.
        while matches!(stmts.last(), Some(Stmt { kind: StmtKind::Empty, .. })) {
            stmts.pop();
        }
        Ok(Block { prefix, decls, stmts, span: start.to(self.prev_span()) })
    }

    fn starts_type(&self) -> bool {
        match self.peek() {
            Tok::Kw(Kw::Integer | Kw::Real | Kw::Boolean | Kw::Character | Kw::Text | Kw::Short | Kw::Long) => true,
            Tok::Kw(Kw::Ref) => *self.peek_at(1) == Tok::LParen,
            _ => false,
        }
    }

    fn starts_declaration(&self) -> bool {
        self.starts_type()
            || matches!(self.peek(), Tok::Kw(Kw::Procedure | Kw::Class | Kw::Array | Kw::Switch | Kw::External))
            || (matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Kw(Kw::Class))
    }

    fn type_spec(&mut self) -> PResult<TypeSpec> {
        let t = self.bump();
        Ok(match t.tok {
            Tok::Kw(Kw::Integer) => TypeSpec::Integer,
            Tok::Kw(Kw::Real) => TypeSpec::Real,
            Tok::Kw(Kw::Boolean) => TypeSpec::Boolean,
            Tok::Kw(Kw::Character) => TypeSpec::Character,
            Tok::Kw(Kw::Text) => TypeSpec::Text,
            Tok::Kw(Kw::Short) => {
                self.expect_kw(Kw::Integer)?;
                TypeSpec::ShortInteger
            }
            Tok::Kw(Kw::Long) => {
                self.expect_kw(Kw::Real)?;
                TypeSpec::LongReal
            }
            Tok::Kw(Kw::Ref) => {
                self.expect(&Tok::LParen, "'('")?;
                let c = self.ident()?;
                self.expect(&Tok::RParen, "')'")?;
                TypeSpec::Ref(c)
            }
            _ => {
                self.pos -= 1;
                return Err(self.unexpected("type"));
            }
        })
    }

    fn declaration(&mut self) -> PResult<Decl> {
        let start = self.span();
        if self.eat_kw(Kw::External) {
            if let Tok::Ident(kind) = self.peek().clone() {
                if kind != "c" {
                    return Err(Diagnostic::error(self.span(), "C is the only language of external procedures"));
                }
                self.bump();
                self.expect_kw(Kw::Procedure)?;
                let id = self.ident()?;
                // C names are case sensitive; take the spelling from the source.
                let lo = (id.span.lo - self.file.base) as usize;
                let hi = (id.span.hi - self.file.base) as usize;
                let name = String::from_utf8_lossy(&self.file.text[lo..hi]).into_owned();
                self.expect_kw(Kw::Is)?;
                let pty = if self.starts_type() { Some(self.type_spec()?) } else { None };
                self.expect_kw(Kw::Procedure)?;
                let decl = self.proc_decl(start, pty)?;
                return Ok(Decl { kind: DeclKind::ExternalC { name, decl }, span: start.to(self.prev_span()) });
            }
            let ty = if self.starts_type() { Some(self.type_spec()?) } else { None };
            let procedure = if ty.is_none() && self.eat_kw(Kw::Class) {
                false
            } else if self.eat_kw(Kw::Procedure) {
                true
            } else {
                return Err(Diagnostic::error(self.span(), "external declarations of other kinds are not supported yet"));
            };
            let mut items = vec![self.external_item()?];
            while self.eat(&Tok::Comma) {
                items.push(self.external_item()?);
            }
            return Ok(Decl { kind: DeclKind::External { procedure, ty, items }, span: start.to(self.prev_span()) });
        }
        if self.is_kw(Kw::Switch) {
            self.bump();
            let name = self.ident()?;
            self.expect(&Tok::Assign, "':='")?;
            let mut targets = vec![self.expr()?];
            while self.eat(&Tok::Comma) {
                targets.push(self.expr()?);
            }
            return Ok(Decl { kind: DeclKind::Switch { name, targets }, span: start.to(self.prev_span()) });
        }
        if matches!(self.peek(), Tok::Ident(_)) || self.is_kw(Kw::Class) {
            let prefix = if self.is_kw(Kw::Class) { None } else { Some(self.ident()?) };
            self.expect_kw(Kw::Class)?;
            let c = self.class_decl(start, prefix)?;
            return Ok(Decl { kind: DeclKind::Class(c), span: start.to(self.prev_span()) });
        }
        let ty = if self.starts_type() { Some(self.type_spec()?) } else { None };
        if self.eat_kw(Kw::Procedure) {
            let p = self.proc_decl(start, ty)?;
            return Ok(Decl { kind: DeclKind::Proc(p), span: start.to(self.prev_span()) });
        }
        if self.eat_kw(Kw::Array) {
            let mut segments = Vec::new();
            loop {
                let names = self.ident_list()?;
                self.expect(&Tok::LParen, "'(' and array bounds")?;
                let mut bounds = Vec::new();
                loop {
                    let lo = self.expr()?;
                    self.expect(&Tok::Colon, "':'")?;
                    let hi = self.expr()?;
                    bounds.push((lo, hi));
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RParen, "')'")?;
                segments.push(ArraySegment { names, bounds });
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            return Ok(Decl { kind: DeclKind::Array { ty, segments }, span: start.to(self.prev_span()) });
        }
        let ty = match ty {
            Some(t) => t,
            None => return Err(self.unexpected("declaration")),
        };
        let mut names = Vec::new();
        loop {
            let id = self.ident()?;
            let value = if self.eat(&Tok::Eq) { Some(self.expr()?) } else { None };
            names.push((id, value));
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        Ok(Decl { kind: DeclKind::Var { ty, names }, span: start.to(self.prev_span()) })
    }

    fn formal_params(&mut self) -> PResult<Vec<Ident>> {
        if self.eat(&Tok::LParen) {
            let names = self.ident_list()?;
            self.expect(&Tok::RParen, "')'")?;
            Ok(names)
        } else {
            Ok(Vec::new())
        }
    }

    fn starts_spec(&self) -> bool {
        self.starts_type() || matches!(self.peek(), Tok::Kw(Kw::Procedure | Kw::Array | Kw::Label | Kw::Switch))
    }

    /// Parses one specification (`integer a, b`, `procedure p is ...`),
    /// without its terminating `;`.
    fn spec(&mut self) -> PResult<(ParamSpec, Vec<Ident>)> {
        let start = self.span();
        if self.eat_kw(Kw::Label) {
            return Ok((ParamSpec::Label, self.ident_list()?));
        }
        if self.eat_kw(Kw::Switch) {
            return Ok((ParamSpec::Switch, self.ident_list()?));
        }
        let ty = if self.starts_type() { Some(self.type_spec()?) } else { None };
        if self.eat_kw(Kw::Array) {
            return Ok((ParamSpec::Array(ty), self.ident_list()?));
        }
        if self.eat_kw(Kw::Procedure) {
            let names = self.ident_list()?;
            if self.eat_kw(Kw::Is) {
                let pty = if self.starts_type() { Some(self.type_spec()?) } else { None };
                self.expect_kw(Kw::Procedure)?;
                let p = self.proc_decl(start, pty)?;
                return Ok((ParamSpec::Proc(ty, Some(Box::new(p))), names));
            }
            return Ok((ParamSpec::Proc(ty, None), names));
        }
        match ty {
            Some(t) => Ok((ParamSpec::Simple(t), self.ident_list()?)),
            None => Err(self.unexpected("specification")),
        }
    }

    /// Parses the value, name and specification parts for `names`.
    fn param_specs(&mut self, names: Vec<Ident>) -> PResult<Vec<Param>> {
        let mut modes: Vec<Mode> = vec![Mode::Default; names.len()];
        let mut specs: Vec<Option<ParamSpec>> = vec![None; names.len()];
        let find = |names: &[Ident], id: &Ident| -> PResult<usize> {
            names
                .iter()
                .position(|n| n.name == id.name)
                .ok_or_else(|| Diagnostic::error(id.span, format!("'{}' is not a parameter", id.name)))
        };
        loop {
            if self.is_kw(Kw::Value) || self.is_kw(Kw::Name) {
                let mode = if self.bump().tok == Tok::Kw(Kw::Value) { Mode::Value } else { Mode::Name };
                for id in self.ident_list()? {
                    let i = find(&names, &id)?;
                    modes[i] = mode;
                }
                self.expect(&Tok::Semi, "';'")?;
            } else if self.starts_spec() {
                let (spec, ids) = self.spec()?;
                for id in ids {
                    let i = find(&names, &id)?;
                    specs[i] = Some(spec.clone());
                }
                self.expect(&Tok::Semi, "';'")?;
            } else {
                break;
            }
        }
        names
            .into_iter()
            .zip(modes)
            .zip(specs)
            .map(|((name, mode), spec)| match spec {
                Some(spec) => Ok(Param { name, mode, spec }),
                None => Err(Diagnostic::error(name.span, format!("parameter '{}' has no specification", name.name))),
            })
            .collect()
    }

    /// Parses after `procedure`.
    fn proc_decl(&mut self, start: Span, result: Option<TypeSpec>) -> PResult<ProcDecl> {
        let name = self.ident()?;
        let names = self.formal_params()?;
        self.expect(&Tok::Semi, "';'")?;
        let params = if names.is_empty() { Vec::new() } else { self.param_specs(names)? };
        let body = self.statement()?;
        Ok(ProcDecl { name, result, params, body: Box::new(body), span: start.to(self.prev_span()) })
    }

    /// Parses after `class`.
    fn class_decl(&mut self, start: Span, prefix: Option<Ident>) -> PResult<ClassDecl> {
        let name = self.ident()?;
        let names = self.formal_params()?;
        self.expect(&Tok::Semi, "';'")?;
        let params = if names.is_empty() { Vec::new() } else { self.param_specs(names)? };
        let mut virtuals = Vec::new();
        let mut protections = Vec::new();
        loop {
            if self.eat_kw(Kw::Virtual) {
                self.expect(&Tok::Colon, "':'")?;
                while self.starts_spec() {
                    let (spec, ids) = self.spec()?;
                    for id in ids {
                        virtuals.push(VirtualSpec { name: id, spec: spec.clone() });
                    }
                    self.expect(&Tok::Semi, "';'")?;
                }
            } else if self.is_kw(Kw::Hidden) || self.is_kw(Kw::Protected) {
                let mut p = Protection { hidden: false, protected: false, names: Vec::new() };
                while self.is_kw(Kw::Hidden) || self.is_kw(Kw::Protected) {
                    if self.eat_kw(Kw::Hidden) {
                        p.hidden = true;
                    } else {
                        self.bump();
                        p.protected = true;
                    }
                }
                p.names.push(self.ident()?);
                while self.eat(&Tok::Comma) {
                    p.names.push(self.ident()?);
                }
                self.expect(&Tok::Semi, "';'")?;
                protections.push(p);
            } else {
                break;
            }
        }
        let body = self.statement()?;
        Ok(ClassDecl { name, prefix, params, protections, virtuals, body: Box::new(body), span: start.to(self.prev_span()) })
    }

    // ---- Statements --------------------------------------------------

    fn statement(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let kind = match self.peek().clone() {
            Tok::Semi | Tok::Kw(Kw::End | Kw::Else | Kw::Otherwise | Kw::When) => StmtKind::Empty,
            Tok::Kw(Kw::Begin) => {
                self.bump();
                StmtKind::Block(self.block_body(start, None)?)
            }
            Tok::Kw(Kw::If) => {
                self.bump();
                let cond = self.expr()?;
                self.expect_kw(Kw::Then)?;
                let then = Box::new(self.statement()?);
                let els = if self.eat_kw(Kw::Else) { Some(Box::new(self.statement()?)) } else { None };
                StmtKind::If { cond, then, els }
            }
            Tok::Kw(Kw::While) => {
                self.bump();
                let cond = self.expr()?;
                self.expect_kw(Kw::Do)?;
                StmtKind::While { cond, body: Box::new(self.statement()?) }
            }
            Tok::Kw(Kw::For) => self.for_stmt()?,
            Tok::Kw(Kw::Inspect) => self.inspect_stmt()?,
            Tok::Kw(Kw::Inner) => {
                self.bump();
                StmtKind::Inner
            }
            Tok::Kw(Kw::Goto) => {
                self.bump();
                StmtKind::Goto(self.expr()?)
            }
            Tok::Ident(ref s) if s == "go" && *self.peek_at(1) == Tok::Ident("to".into()) => {
                self.bump();
                self.bump();
                StmtKind::Goto(self.expr()?)
            }
            Tok::Kw(k @ (Kw::Activate | Kw::Reactivate)) => {
                self.bump();
                let obj = self.expr()?;
                let how = match self.peek() {
                    Tok::Kw(k2 @ (Kw::At | Kw::Delay)) => {
                        let at = *k2 == Kw::At;
                        self.bump();
                        let time = self.expr()?;
                        let prior = self.eat(&Tok::Kw(Kw::Prior));
                        if at {
                            Activation::At { time, prior }
                        } else {
                            Activation::Delay { time, prior }
                        }
                    }
                    Tok::Kw(Kw::Before) => {
                        self.bump();
                        Activation::Before(self.expr()?)
                    }
                    Tok::Kw(Kw::After) => {
                        self.bump();
                        Activation::After(self.expr()?)
                    }
                    _ => Activation::Direct,
                };
                StmtKind::Activate { reactivate: k == Kw::Reactivate, obj, how }
            }
            Tok::Ident(_) if *self.peek_at(1) == Tok::Colon => {
                let label = self.ident()?;
                self.bump();
                StmtKind::Labeled { label, stmt: Box::new(self.statement()?) }
            }
            _ => {
                let e = self.expr()?;
                if self.is_kw(Kw::Begin) {
                    return self.prefixed_block(start, e);
                }
                if matches!(self.peek(), Tok::Assign | Tok::RefAssign) {
                    let op = if self.bump().tok == Tok::Assign { AssignOp::Value } else { AssignOp::Ref };
                    let mut targets = vec![e];
                    let mut value = self.expr()?;
                    while matches!(self.peek(), Tok::Assign | Tok::RefAssign) {
                        let next = if self.bump().tok == Tok::Assign { AssignOp::Value } else { AssignOp::Ref };
                        if next != op {
                            return Err(Diagnostic::error(self.prev_span(), "mixed ':=' and ':-' in one assignment"));
                        }
                        targets.push(value);
                        value = self.expr()?;
                    }
                    StmtKind::Assign { targets, op, value }
                } else {
                    StmtKind::Expr(e)
                }
            }
        };
        Ok(Stmt { kind, span: start.to(self.prev_span()) })
    }

    fn prefixed_block(&mut self, start: Span, e: Expr) -> PResult<Stmt> {
        let prefix = match e.kind {
            ExprKind::Name(id) => (id, Vec::new()),
            ExprKind::Call { callee, args } => match callee.kind {
                ExprKind::Name(id) => (id, args),
                _ => return Err(Diagnostic::error(e.span, "expected a class name before 'begin'")),
            },
            _ => return Err(Diagnostic::error(e.span, "expected a class name before 'begin'")),
        };
        let begin = self.expect_kw(Kw::Begin)?;
        let block = self.block_body(begin, Some(prefix))?;
        Ok(Stmt { kind: StmtKind::Block(block), span: start.to(self.prev_span()) })
    }

    fn for_stmt(&mut self) -> PResult<StmtKind> {
        self.bump();
        let var = self.ident()?;
        let op = match self.bump().tok {
            Tok::Assign => AssignOp::Value,
            Tok::RefAssign => AssignOp::Ref,
            _ => {
                self.pos -= 1;
                return Err(self.unexpected("':=' or ':-'"));
            }
        };
        let mut elems = Vec::new();
        loop {
            let e = self.expr()?;
            if self.eat_kw(Kw::Step) {
                let step = self.expr()?;
                self.expect_kw(Kw::Until)?;
                let until = self.expr()?;
                elems.push(ForElem::StepUntil { init: e, step, until });
            } else if self.eat_kw(Kw::While) {
                let cond = self.expr()?;
                elems.push(ForElem::While { value: e, cond });
            } else {
                elems.push(ForElem::Expr(e));
            }
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect_kw(Kw::Do)?;
        let body = Box::new(self.statement()?);
        Ok(StmtKind::For { var, op, elems, body })
    }

    fn inspect_stmt(&mut self) -> PResult<StmtKind> {
        self.bump();
        let obj = self.expr()?;
        let mut do_ = None;
        let mut whens = Vec::new();
        if self.eat_kw(Kw::Do) {
            do_ = Some(Box::new(self.statement()?));
        } else {
            while self.eat_kw(Kw::When) {
                let class = self.ident()?;
                self.expect_kw(Kw::Do)?;
                let body = self.statement()?;
                whens.push(WhenClause { class, body });
            }
            if whens.is_empty() {
                return Err(self.unexpected("'do' or 'when'"));
            }
        }
        let otherwise = if self.eat_kw(Kw::Otherwise) { Some(Box::new(self.statement()?)) } else { None };
        Ok(StmtKind::Inspect { obj, do_, whens, otherwise })
    }

    // ---- Expressions -------------------------------------------------

    pub fn expr(&mut self) -> PResult<Expr> {
        if self.is_kw(Kw::If) {
            let start = self.bump().span;
            let cond = self.expr()?;
            self.expect_kw(Kw::Then)?;
            let then = self.or_else()?;
            self.expect_kw(Kw::Else)?;
            let els = self.expr()?;
            let span = start.to(els.span);
            return Ok(Expr {
                kind: ExprKind::If { cond: Box::new(cond), then: Box::new(then), els: Box::new(els) },
                span,
            });
        }
        self.or_else()
    }

    fn binary(lhs: Expr, op: BinOp, rhs: Expr) -> Expr {
        let span = lhs.span.to(rhs.span);
        Expr { kind: ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span }
    }

    fn or_else(&mut self) -> PResult<Expr> {
        let mut e = self.and_then()?;
        while self.is_kw(Kw::Or) && *self.peek_at(1) == Tok::Kw(Kw::Else) {
            self.bump();
            self.bump();
            let r = self.and_then()?;
            e = Self::binary(e, BinOp::OrElse, r);
        }
        Ok(e)
    }

    fn and_then(&mut self) -> PResult<Expr> {
        let mut e = self.eqv()?;
        while self.is_kw(Kw::And) && *self.peek_at(1) == Tok::Kw(Kw::Then) {
            self.bump();
            self.bump();
            let r = self.eqv()?;
            e = Self::binary(e, BinOp::AndThen, r);
        }
        Ok(e)
    }

    fn eqv(&mut self) -> PResult<Expr> {
        let mut e = self.imp()?;
        while self.eat_kw(Kw::Eqv) {
            let r = self.imp()?;
            e = Self::binary(e, BinOp::Eqv, r);
        }
        Ok(e)
    }

    fn imp(&mut self) -> PResult<Expr> {
        let mut e = self.or()?;
        while self.eat_kw(Kw::Imp) {
            let r = self.or()?;
            e = Self::binary(e, BinOp::Imp, r);
        }
        Ok(e)
    }

    fn or(&mut self) -> PResult<Expr> {
        let mut e = self.and()?;
        while self.is_kw(Kw::Or) && *self.peek_at(1) != Tok::Kw(Kw::Else) {
            self.bump();
            let r = self.and()?;
            e = Self::binary(e, BinOp::Or, r);
        }
        Ok(e)
    }

    fn and(&mut self) -> PResult<Expr> {
        let mut e = self.not()?;
        while self.is_kw(Kw::And) && *self.peek_at(1) != Tok::Kw(Kw::Then) {
            self.bump();
            let r = self.not()?;
            e = Self::binary(e, BinOp::And, r);
        }
        Ok(e)
    }

    fn not(&mut self) -> PResult<Expr> {
        if self.is_kw(Kw::Not) {
            let start = self.bump().span;
            let e = self.not()?;
            let span = start.to(e.span);
            return Ok(Expr { kind: ExprKind::Unary { op: UnOp::Not, expr: Box::new(e) }, span });
        }
        self.relation()
    }

    fn relation(&mut self) -> PResult<Expr> {
        let e = self.concat()?;
        let op = match self.peek() {
            Tok::Eq | Tok::Kw(Kw::EqKw) => BinOp::Eq,
            Tok::Ne | Tok::Kw(Kw::NeKw) => BinOp::Ne,
            Tok::Lt | Tok::Kw(Kw::LtKw) => BinOp::Lt,
            Tok::Le | Tok::Kw(Kw::LeKw) => BinOp::Le,
            Tok::Gt | Tok::Kw(Kw::GtKw) => BinOp::Gt,
            Tok::Ge | Tok::Kw(Kw::GeKw) => BinOp::Ge,
            Tok::RefEq => BinOp::RefEq,
            Tok::RefNe => BinOp::RefNe,
            Tok::Kw(Kw::Is) | Tok::Kw(Kw::In) => {
                let is = self.bump().tok == Tok::Kw(Kw::Is);
                let class = self.ident()?;
                let span = e.span.to(class.span);
                let obj = Box::new(e);
                let kind = if is { ExprKind::Is { obj, class } } else { ExprKind::In { obj, class } };
                return Ok(Expr { kind, span });
            }
            _ => return Ok(e),
        };
        self.bump();
        let r = self.concat()?;
        Ok(Self::binary(e, op, r))
    }

    fn concat(&mut self) -> PResult<Expr> {
        let mut e = self.arith()?;
        while self.eat(&Tok::Amp) {
            let r = self.arith()?;
            e = Self::binary(e, BinOp::Concat, r);
        }
        Ok(e)
    }

    fn arith(&mut self) -> PResult<Expr> {
        let mut e = match self.peek() {
            Tok::Plus | Tok::Minus => {
                let t = self.bump();
                let op = if t.tok == Tok::Minus { UnOp::Neg } else { UnOp::Plus };
                let e = self.term()?;
                let span = t.span.to(e.span);
                Expr { kind: ExprKind::Unary { op, expr: Box::new(e) }, span }
            }
            _ => self.term()?,
        };
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => return Ok(e),
            };
            self.bump();
            let r = self.term()?;
            e = Self::binary(e, op, r);
        }
    }

    fn term(&mut self) -> PResult<Expr> {
        let mut e = self.factor()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::IntDiv => BinOp::IntDiv,
                _ => return Ok(e),
            };
            self.bump();
            let r = self.factor()?;
            e = Self::binary(e, op, r);
        }
    }

    fn factor(&mut self) -> PResult<Expr> {
        let mut e = self.primary()?;
        while self.eat(&Tok::Power) {
            let r = if matches!(self.peek(), Tok::Minus | Tok::Plus) {
                let t = self.bump();
                let op = if t.tok == Tok::Minus { UnOp::Neg } else { UnOp::Plus };
                let p = self.primary()?;
                let span = t.span.to(p.span);
                Expr { kind: ExprKind::Unary { op, expr: Box::new(p) }, span }
            } else {
                self.primary()?
            };
            e = Self::binary(e, BinOp::Pow, r);
        }
        Ok(e)
    }

    fn args(&mut self) -> PResult<Vec<Expr>> {
        let mut args = Vec::new();
        if self.eat(&Tok::LParen) {
            loop {
                args.push(self.expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(&Tok::RParen, "')'")?;
        }
        Ok(args)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let start = self.span();
        let t = self.bump();
        let mut e = match t.tok {
            Tok::Int(v) => Expr { kind: ExprKind::Int(v), span: start },
            Tok::Real(v) => Expr { kind: ExprKind::Real(v), span: start },
            Tok::Char(v) => Expr { kind: ExprKind::Char(v), span: start },
            Tok::Text(v) => Expr { kind: ExprKind::Text(v), span: start },
            Tok::Kw(Kw::True) => Expr { kind: ExprKind::Bool(true), span: start },
            Tok::Kw(Kw::False) => Expr { kind: ExprKind::Bool(false), span: start },
            Tok::Kw(Kw::None) => Expr { kind: ExprKind::None, span: start },
            Tok::Kw(Kw::Notext) => Expr { kind: ExprKind::Notext, span: start },
            Tok::Kw(Kw::This) => {
                let c = self.ident()?;
                Expr { kind: ExprKind::This(c), span: start.to(self.prev_span()) }
            }
            Tok::Kw(Kw::New) => {
                let class = self.ident()?;
                let args = self.args()?;
                Expr { kind: ExprKind::New { class, args }, span: start.to(self.prev_span()) }
            }
            Tok::LParen => {
                let e = self.expr()?;
                self.expect(&Tok::RParen, "')'")?;
                Expr { kind: ExprKind::Paren(Box::new(e)), span: start.to(self.prev_span()) }
            }
            Tok::Ident(name) => {
                let id = Ident { name, span: start };
                let e = Expr { kind: ExprKind::Name(id), span: start };
                self.call_suffix(e)?
            }
            _ => {
                self.pos -= 1;
                return Err(self.unexpected("expression"));
            }
        };
        loop {
            if self.eat(&Tok::Dot) {
                let attr = self.ident()?;
                let span = e.span.to(attr.span);
                e = Expr { kind: ExprKind::Dot { obj: Box::new(e), attr }, span };
                e = self.call_suffix(e)?;
            } else if self.eat_kw(Kw::Qua) {
                let class = self.ident()?;
                let span = e.span.to(class.span);
                e = Expr { kind: ExprKind::Qua { obj: Box::new(e), class }, span };
            } else {
                return Ok(e);
            }
        }
    }

    fn call_suffix(&mut self, callee: Expr) -> PResult<Expr> {
        if *self.peek() != Tok::LParen {
            return Ok(callee);
        }
        let args = self.args()?;
        let span = callee.span.to(self.prev_span());
        Ok(Expr { kind: ExprKind::Call { callee: Box::new(callee), args }, span })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> Program {
        let f = SourceFile::new("t.sim", src.as_bytes().to_vec());
        match crate::parse(&f) {
            Ok(p) => p,
            Err(d) => panic!("{}", d.render(&f)),
        }
    }

    #[test]
    fn simple_program() {
        let p = parse("begin integer i; i := 1 + 2 * 3; outint(i, 0); outimage end");
        assert_eq!(p.block.decls.len(), 1);
        assert_eq!(p.block.stmts.len(), 3);
    }

    #[test]
    fn classes_and_procedures() {
        let p = parse(
            "begin
               class A(x); integer x; begin integer y; y := x end;
               A class B; ;
               integer procedure sq(n); value n; integer n; sq := n * n;
               ref(A) a;
               a :- new B(3);
             end",
        );
        assert_eq!(p.block.decls.len(), 4);
        match &p.block.decls[1].kind {
            DeclKind::Class(c) => assert_eq!(c.prefix.as_ref().unwrap().name, "a"),
            _ => panic!(),
        }
    }

    #[test]
    fn precedence() {
        let p = parse("begin b := not x = y and z end");
        match &p.block.stmts[0].kind {
            StmtKind::Assign { value, .. } => match &value.kind {
                ExprKind::Binary { op: BinOp::And, lhs, .. } => {
                    assert!(matches!(lhs.kind, ExprKind::Unary { op: UnOp::Not, .. }))
                }
                other => panic!("{:?}", other),
            },
            _ => panic!(),
        }
    }

    #[test]
    fn prefixed_block() {
        let p = parse("Simulation begin hold(1) end");
        assert_eq!(p.block.prefix.as_ref().unwrap().0.name, "simulation");
    }
}
