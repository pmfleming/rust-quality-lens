//! Which identifiers a token window keeps.
//!
//! An identifier keeps its spelling in a window's key when it names what the
//! code refers to rather than what it binds: a name right after `.` (a field
//! or a method), a segment of a `::` path, or the name before the `:` of an
//! entry of a `{ }` list (a struct field in a literal, a pattern or a
//! declaration, or a quoted key such as a `json!` key). Every other
//! identifier (local variables, parameters, closures, bare function and macro
//! names, the names declarations introduce) is normalized, and so are all the
//! words of string and character literals and of comments, apart from such a
//! quoted key. Renamed copies still match; two lists of different fields, or
//! two chains of different methods, do not.
use regex::Regex;

/// What a token of source text lies in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Code,
    /// A string or character literal.
    Literal,
    Comment,
}

struct Lexeme<'a> {
    text: &'a str,
    line: usize,
    kind: Kind,
}

/// Calls `emit(token, line, kept)` for each token `token_re` finds in `text`,
/// line by line, where `kept` says that the token is an identifier whose
/// spelling the window keys keep.
pub(super) fn scan<'a>(
    text: &'a str,
    token_re: &Regex,
    mut emit: impl FnMut(&'a str, usize, bool),
) {
    let quoted = Quoted::new(text);
    let mut lexed = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let offset = line.as_ptr().addr() - text.as_ptr().addr();
        lexed.extend(token_re.find_iter(line).map(|token| Lexeme {
            text: token.as_str(),
            line: index + 1,
            kind: quoted.kind(offset + token.start()),
        }));
    }
    // The open brackets of the code around each token, innermost last.
    let mut open = Vec::new();
    for (index, lexeme) in lexed.iter().enumerate() {
        emit(
            lexeme.text,
            lexeme.line,
            kept(&lexed, index, open.last().copied()),
        );
        if lexeme.kind == Kind::Code {
            match lexeme.text {
                "{" | "(" | "[" => open.push(lexeme.text),
                "}" | ")" | "]" => {
                    open.pop();
                }
                _ => {}
            }
        }
    }
}

pub(super) fn is_identifier(token: &str) -> bool {
    token
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
}

/// Whether the identifier at `index` keeps its spelling; `innermost` is the
/// innermost bracket open around it.
fn kept(lexed: &[Lexeme<'_>], index: usize, innermost: Option<&str>) -> bool {
    let lexeme = &lexed[index];
    if lexeme.kind == Kind::Comment || !is_identifier(lexeme.text) {
        return false;
    }
    let previous = code_neighbour(lexed, index, -1);
    let next = code_neighbour(lexed, index, 1);
    let text = |neighbour: Option<usize>| neighbour.map(|at| lexed[at].text);
    let entry = matches!(text(previous), Some("{" | ","))
        && text(next) == Some(":")
        && innermost == Some("{");
    if entry {
        return true;
    }
    // A range (`0..end`) ends with a local, not a member.
    let member = text(previous) == Some(".")
        && previous
            .and_then(|at| code_neighbour(lexed, at, -1))
            .map(|at| lexed[at].text)
            != Some(".");
    lexeme.kind == Kind::Code
        && (member || text(previous) == Some("::") || text(next) == Some("::"))
}

/// The index of the nearest token before (`step` -1) or after (`step` 1)
/// `index` outside comments, when it is code.
fn code_neighbour(lexed: &[Lexeme<'_>], index: usize, step: isize) -> Option<usize> {
    let mut at = index;
    loop {
        at = at.checked_add_signed(step)?;
        match lexed.get(at)?.kind {
            Kind::Comment => {}
            Kind::Code => return Some(at),
            Kind::Literal => return None,
        }
    }
}

/// The byte ranges of a file's literals and comments, in order.
struct Quoted(Vec<(usize, usize, Kind)>);

impl Quoted {
    fn new(text: &str) -> Self {
        let mut ranges = Vec::new();
        let mut at = 0;
        let opens = |byte: &u8| matches!(byte, b'/' | b'"' | b'\'' | b'r');
        while let Some(found) = text.as_bytes()[at..].iter().position(opens) {
            at += found;
            match quoted_at(text, at) {
                Some((end, kind)) => {
                    ranges.push((at, end, kind));
                    at = end;
                }
                None => at += 1,
            }
        }
        Self(ranges)
    }

    /// What the byte at `offset` lies in.
    fn kind(&self, offset: usize) -> Kind {
        let after = self.0.partition_point(|(start, _, _)| *start <= offset);
        match after.checked_sub(1).map(|index| self.0[index]) {
            Some((_, end, kind)) if offset < end => kind,
            _ => Kind::Code,
        }
    }
}

/// The end and kind of the literal or comment that starts at byte `at`, if
/// one does.
fn quoted_at(text: &str, at: usize) -> Option<(usize, Kind)> {
    let bytes = text.as_bytes();
    let next = bytes.get(at + 1).copied();
    match bytes[at] {
        b'/' if next == Some(b'/') => Some((line_end(bytes, at), Kind::Comment)),
        b'/' if next == Some(b'*') => Some((block_comment_end(bytes, at), Kind::Comment)),
        b'"' => Some((string_end(bytes, at + 1), Kind::Literal)),
        b'r' if !continues_identifier(bytes, at) => {
            raw_string_end(bytes, at + 1).map(|end| (end, Kind::Literal))
        }
        b'\'' => char_literal_end(text, at).map(|end| (end, Kind::Literal)),
        _ => None,
    }
}

fn line_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(bytes.len(), |position| from + position)
}

/// The end of the block comment opening at `start`; block comments nest.
fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0usize;
    let mut at = start;
    while at + 1 < bytes.len() {
        match (bytes[at], bytes[at + 1]) {
            (b'/', b'*') => depth += 1,
            (b'*', b'/') => depth -= 1,
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
        if depth == 0 {
            return at;
        }
    }
    bytes.len()
}

/// The end, past its closing quote, of a string whose contents start at
/// `from`.
fn string_end(bytes: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// Whether the byte at `at` continues an identifier begun before it, so an
/// `r` there does not start a raw string (`br` and `cr` prefixes excepted).
fn continues_identifier(bytes: &[u8], at: usize) -> bool {
    let before = |offset: usize| at.checked_sub(offset).map(|index| bytes[index]);
    let word =
        |byte: Option<u8>| byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    match before(1) {
        Some(b'b' | b'c') => word(before(2)),
        byte => word(byte),
    }
}

/// The end of the raw string whose `#`s or opening quote start at `from`,
/// just after its `r`, or `None` when no raw string starts there.
fn raw_string_end(bytes: &[u8], from: usize) -> Option<usize> {
    let hashes = bytes[from..]
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();
    if bytes.get(from + hashes) != Some(&b'"') {
        return None;
    }
    let closes = |at: usize| {
        bytes[at] == b'"'
            && bytes[at + 1..]
                .iter()
                .take(hashes)
                .filter(|byte| **byte == b'#')
                .count()
                == hashes
    };
    let contents = from + hashes + 1;
    Some(
        (contents..bytes.len())
            .find(|&at| closes(at))
            .map_or(bytes.len(), |at| at + 1 + hashes),
    )
}

/// The end of the character literal opening at `start`, or `None` for a
/// lifetime or a label.
fn char_literal_end(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start + 1..)?;
    let mut characters = rest.char_indices();
    let (_, first) = characters.next()?;
    if first == '\\' {
        let (escaped_at, escaped) = characters.next()?;
        let from = escaped_at + escaped.len_utf8();
        let close = rest[from..].find('\'')?;
        return Some(start + 1 + from + close + 1);
    }
    let (offset, second) = characters.next()?;
    (second == '\'').then_some(start + 1 + offset + 1)
}
