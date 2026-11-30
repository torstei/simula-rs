use std::path::Path;

/// A byte range in a source file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub lo: u32,
    pub hi: u32,
}

impl Span {
    pub fn new(lo: usize, hi: usize) -> Span {
        Span { lo: lo as u32, hi: hi as u32 }
    }

    pub fn to(self, other: Span) -> Span {
        Span { lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }
}

/// A source file held as Latin-1 bytes, Simula's character set.  Its
/// spans start at `base`, so that spans of different files can be told
/// apart.
pub struct SourceFile {
    pub name: String,
    pub text: Vec<u8>,
    pub base: u32,
    line_starts: Vec<usize>,
}

impl SourceFile {
    /// Builds a source file from raw bytes.  Valid UTF-8 is decoded and
    /// narrowed to Latin-1; anything else is taken as Latin-1 already.
    pub fn new(name: impl Into<String>, raw: Vec<u8>) -> SourceFile {
        let text = match std::str::from_utf8(&raw) {
            Ok(s) if s.chars().all(|c| (c as u32) < 256) => s.chars().map(|c| c as u8).collect(),
            _ => raw,
        };
        let mut line_starts = vec![0];
        for (i, &b) in text.iter().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        SourceFile { name: name.into(), text, base: 0, line_starts }
    }

    /// A source file whose spans start at `base`.
    pub fn with_base(name: impl Into<String>, raw: Vec<u8>, base: u32) -> SourceFile {
        SourceFile { base, ..SourceFile::new(name, raw) }
    }

    /// Whether a span offset lies in this file.
    pub fn contains(&self, offset: u32) -> bool {
        offset >= self.base && ((offset - self.base) as usize) <= self.text.len()
    }

    pub fn read(path: &Path) -> std::io::Result<SourceFile> {
        Ok(SourceFile::new(path.display().to_string(), std::fs::read(path)?))
    }

    /// One-based line and column of a byte offset.
    pub fn line_col(&self, offset: u32) -> (u32, u32) {
        let offset = (offset - self.base) as usize;
        let line = match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        (line as u32 + 1, (offset - self.line_starts[line]) as u32 + 1)
    }

    pub fn line(&self, offset: u32) -> u32 {
        self.line_col(offset).0
    }

    /// The text of a one-based line, without its newline.
    pub fn line_text(&self, line: u32) -> String {
        let start = self.line_starts[(line - 1) as usize];
        let end = self.text[start..].iter().position(|&b| b == b'\n').map_or(self.text.len(), |p| start + p);
        self.text[start..end].iter().map(|&b| b as char).collect()
    }
}
