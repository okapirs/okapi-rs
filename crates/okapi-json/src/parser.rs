use okapi_core::FilterError;

use crate::chars::{is_digit, is_letter, is_whitespace};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarKind {
    /// A quoted string. `escaped` tells whether it contains a backslash, `control`
    /// whether it contains a raw control character.
    String { escaped: bool, control: bool },
    /// A number, a literal or an unquoted word.
    Other,
}

#[derive(Debug, Clone, Copy)]
pub struct Scalar<'a> {
    /// The text as written, without quotes.
    pub raw: &'a str,
    /// Where `raw` starts in the input.
    pub offset: usize,
    pub kind: ScalarKind,
}

pub trait Handler<'a> {
    fn key(&mut self, key: Scalar<'a>);
    fn value(&mut self, value: Scalar<'a>);
    fn start_object(&mut self);
    fn end_object(&mut self);
    fn start_list(&mut self);
    fn end_list(&mut self);
}

#[derive(Clone, Copy)]
enum Container {
    Object,
    List,
}

/// Parses JSON as leniently as Okapi: comments, single quotes and unquoted words
/// are accepted. Nesting depth is limited by memory, not by the call stack.
pub fn parse<'a>(input: &'a str, handler: &mut impl Handler<'a>) -> Result<(), FilterError> {
    let mut lexer = Lexer { input, position: 0 };
    let mut open = Vec::new();
    lexer.skip_ignorable()?;
    loop {
        let entered = match lexer.peek() {
            Some(b'{') => {
                lexer.position += 1;
                handler.start_object();
                open.push(Container::Object);
                lexer.skip_ignorable()?;
                if lexer.peek() != Some(b'}') {
                    lexer.member_key(handler)?;
                    true
                } else {
                    false
                }
            }
            Some(b'[') => {
                lexer.position += 1;
                handler.start_list();
                open.push(Container::List);
                lexer.skip_ignorable()?;
                lexer.peek() != Some(b']')
            }
            _ => {
                handler.value(lexer.scalar("a value")?);
                lexer.skip_ignorable()?;
                false
            }
        };
        if entered {
            continue;
        }
        // A value is complete: close containers until another value follows.
        loop {
            let Some(&container) = open.last() else {
                return match lexer.peek() {
                    None => Ok(()),
                    Some(_) => Err(lexer.error("expected the end of the document")),
                };
            };
            match (container, lexer.peek()) {
                (Container::Object, Some(b'}')) => handler.end_object(),
                (Container::List, Some(b']')) => handler.end_list(),
                (_, Some(b',')) => {
                    lexer.position += 1;
                    lexer.skip_ignorable()?;
                    if let Container::Object = container {
                        lexer.member_key(handler)?;
                    }
                    break;
                }
                (Container::Object, _) => return Err(lexer.error("expected ',' or '}'")),
                (Container::List, _) => return Err(lexer.error("expected ',' or ']'")),
            }
            open.pop();
            lexer.position += 1;
            lexer.skip_ignorable()?;
        }
    }
}

struct Lexer<'a> {
    input: &'a str,
    position: usize,
}

/// Bytes a string may contain without a closer look.
const ORDINARY: [bool; 256] = {
    let mut table = [true; 256];
    let mut byte = 0;
    while byte < 0x20 {
        table[byte] = false;
        byte += 1;
    }
    table[b'"' as usize] = false;
    table[b'\'' as usize] = false;
    table[b'\\' as usize] = false;
    table
};

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.position).copied()
    }

    fn rest(&self) -> &'a str {
        &self.input[self.position..]
    }

    fn error(&self, message: &str) -> FilterError {
        FilterError::syntax_at(self.input, self.position, message)
    }

    /// Reads a key and the colon after it, leaving the lexer at the value.
    fn member_key(&mut self, handler: &mut impl Handler<'a>) -> Result<(), FilterError> {
        let key = self.scalar("a key")?;
        self.skip_ignorable()?;
        if self.peek() != Some(b':') {
            return Err(self.error("expected ':'"));
        }
        self.position += 1;
        self.skip_ignorable()?;
        handler.key(key);
        Ok(())
    }

    fn scalar(&mut self, expected: &str) -> Result<Scalar<'a>, FilterError> {
        match self.peek() {
            Some(quote @ (b'"' | b'\'')) => self.string(quote),
            _ => {
                let length = word_length(self.rest()).max(number_length(self.rest()));
                if length == 0 {
                    return Err(self.error(&format!("expected {expected}")));
                }
                let offset = self.position;
                self.position += length;
                let raw = &self.input[offset..self.position];
                Ok(Scalar {
                    raw,
                    offset,
                    kind: ScalarKind::Other,
                })
            }
        }
    }

    fn string(&mut self, quote: u8) -> Result<Scalar<'a>, FilterError> {
        let bytes = self.input.as_bytes();
        let start = self.position;
        let mut end = start + 1;
        let (mut escaped, mut control) = (false, false);
        loop {
            while bytes.get(end).is_some_and(|&byte| ORDINARY[byte as usize]) {
                end += 1;
            }
            self.position = end;
            match bytes.get(end) {
                None => {
                    self.position = start;
                    return Err(self.error("the string is not closed"));
                }
                Some(&byte) if byte == quote => break,
                Some(b'"' | b'\'') => end += 1,
                Some(b'\\') => {
                    escaped = true;
                    end += match bytes.get(end + 1) {
                        Some(b'r' | b'n' | b'f' | b'b' | b't' | b'\\' | b'/') => 2,
                        Some(&byte) if byte == quote => 2,
                        Some(b'u') if is_hex4(bytes.get(end + 2..end + 6)) => 6,
                        _ => return Err(self.error("invalid escape sequence")),
                    };
                }
                Some(b'\r' | b'\n' | 0x0C | b'\t') => {
                    return Err(self.error("line breaks and tabs must be escaped in a string"));
                }
                Some(_) => {
                    control = true;
                    end += 1;
                }
            }
        }
        self.position = end + 1;
        let kind = ScalarKind::String { escaped, control };
        Ok(Scalar {
            raw: &self.input[start + 1..end],
            offset: start + 1,
            kind,
        })
    }

    /// Skips whitespace and comments.
    fn skip_ignorable(&mut self) -> Result<(), FilterError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r' | 0x0C) => self.position += 1,
                Some(b'#') => self.skip_line(),
                Some(b'/') if self.rest().starts_with("//") => self.skip_line(),
                Some(b'/') if self.rest().starts_with("/*") => self.skip_block_comment()?,
                Some(b'<') if self.rest().starts_with("<!--") => match self.rest().find("-->") {
                    Some(end) => self.position += end + 3,
                    None => return Err(self.error("the comment is not closed")),
                },
                Some(0x80..) => match self.rest().chars().next() {
                    Some(c) if is_whitespace(c) => self.position += c.len_utf8(),
                    _ => return Ok(()),
                },
                _ => return Ok(()),
            }
        }
    }

    fn skip_line(&mut self) {
        self.position += self.rest().find(['\n', '\r']).unwrap_or(self.rest().len());
    }

    /// Block comments nest.
    fn skip_block_comment(&mut self) -> Result<(), FilterError> {
        let bytes = self.rest().as_bytes();
        let (mut depth, mut i) = (0usize, 0);
        while let Some(pair) = bytes.get(i..i + 2) {
            match pair {
                b"/*" => depth += 1,
                b"*/" => depth -= 1,
                _ => {
                    i += 1;
                    continue;
                }
            }
            i += 2;
            if depth == 0 {
                self.position += i;
                return Ok(());
            }
        }
        Err(self.error("the comment is not closed"))
    }
}

pub fn is_hex4(digits: Option<&[u8]>) -> bool {
    digits.is_some_and(|digits| digits.len() == 4 && digits.iter().all(u8::is_ascii_hexdigit))
}

/// The length of the prefix whose characters all satisfy `accept`.
fn run_length(text: &str, accept: impl Fn(char) -> bool) -> usize {
    text.find(|c| !accept(c)).unwrap_or(text.len())
}

fn word_length(text: &str) -> usize {
    match text.starts_with(is_letter) {
        true => run_length(text, |c| is_letter(c) || is_digit(c)),
        false => 0,
    }
}

fn number_length(text: &str) -> usize {
    let mut length = text.starts_with('-') as usize;
    let integer = run_length(&text[length..], is_digit);
    if integer == 0 {
        return 0;
    }
    length += integer;
    if let Some(fraction) = text[length..].strip_prefix('.') {
        let digits = run_length(fraction, is_digit);
        if digits > 0 {
            length += 1 + digits;
        }
    }
    if let Some(exponent) = text[length..].strip_prefix(['e', 'E']) {
        let sign = exponent.starts_with(['+', '-']) as usize;
        let digits = run_length(&exponent[sign..], is_digit);
        if digits > 0 {
            length += 1 + sign + digits;
        }
    }
    length
}
