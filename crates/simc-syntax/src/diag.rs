use crate::source::{SourceFile, Span};
use std::fmt::Write;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn error(span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic { span, message: message.into() }
    }

    /// Formats as `file:line:col: error: message` followed by the source
    /// line and a caret under the offending text.
    pub fn render(&self, file: &SourceFile) -> String {
        let (line, col) = file.line_col(self.span.lo);
        let text = file.line_text(line);
        let width = if self.span.hi > self.span.lo {
            let (hline, hcol) = file.line_col(self.span.hi);
            if hline == line { (hcol - col).max(1) } else { 1 }
        } else {
            1
        };
        let mut out = String::new();
        let _ = writeln!(out, "{}:{}:{}: error: {}", file.name, line, col, self.message);
        let _ = writeln!(out, "  {}", text);
        let _ = writeln!(out, "  {}{}", " ".repeat(col as usize - 1), "^".repeat(width as usize));
        out
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnostics(pub Vec<Diagnostic>);

impl Diagnostics {
    pub fn push(&mut self, d: Diagnostic) {
        self.0.push(d);
    }

    pub fn error(&mut self, span: Span, message: impl Into<String>) {
        self.0.push(Diagnostic::error(span, message));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn render(&self, file: &SourceFile) -> String {
        self.render_in(&[file])
    }

    /// Renders each diagnostic against the file its span lies in.
    pub fn render_in(&self, files: &[&SourceFile]) -> String {
        self.0
            .iter()
            .map(|d| d.render(files.iter().find(|f| f.contains(d.span.lo)).copied().unwrap_or(files[0])))
            .collect()
    }
}

impl From<Diagnostic> for Diagnostics {
    fn from(d: Diagnostic) -> Diagnostics {
        Diagnostics(vec![d])
    }
}
