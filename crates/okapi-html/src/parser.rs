//! Splits HTML into tags, character references and the text between them.
//!
//! It accepts and rejects the same tags as Jericho, the parser Okapi uses. What
//! only looks like a tag is text.

use std::ops::Range;

use memchr::{memchr, memchr2, memmem};

use crate::reference;
use crate::text::UNIT_MARKER;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    Start,
    End,
    Comment,
    Cdata,
    ProcessingInstruction,
    /// Document type and XML declarations, and server tags such as `<% %>`.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag<'a> {
    pub kind: TagKind,
    /// The name as written. Special tags have the names Jericho gives them, such as
    /// `!--` for a comment.
    pub name: &'a str,
    pub start: usize,
    pub end: usize,
}

impl Tag<'_> {
    pub fn span(&self) -> Range<usize> {
        self.start..self.end
    }

    pub fn is_named(&self, name: &str) -> bool {
        self.kind == TagKind::Start && self.name.eq_ignore_ascii_case(name)
    }

    /// Whether this is a declaration such as `<!ENTITY>`, outside a document type.
    pub fn is_markup_declaration(&self) -> bool {
        self.kind == TagKind::Other
            && self.name.starts_with('!')
            && !self.name.eq_ignore_ascii_case("!doctype")
    }

    /// Whether the tag ends in `/>`.
    pub fn is_self_closing(&self, input: &str) -> bool {
        self.kind == TagKind::Start && input.as_bytes()[self.end - 2] == b'/'
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: Range<usize>,
    pub value: Option<Range<usize>>,
    pub quoted: bool,
}

impl Attribute {
    pub fn end(&self) -> usize {
        match &self.value {
            Some(value) => value.end + usize::from(self.quoted),
            None => self.name.end,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token<'a> {
    Text(Range<usize>),
    /// A character reference and what it stands for, if that is a character.
    Reference(Range<usize>, Option<char>),
    Tag(Tag<'a>),
}

/// Minor errors a tag may have before it counts as text.
const MAX_ERRORS: u32 = 15;

pub struct Parser<'a> {
    input: &'a str,
    position: usize,
    /// A tag or reference that waits until the text before it is delivered.
    waiting: Option<Token<'a>>,
    in_script: bool,
    /// Closing delimiters that do not occur in the rest of the input.
    missing: Vec<&'static str>,
    /// Once a declaration has turned out not to end, where others can end.
    declaration_ends: Option<Vec<DeclarationEnd>>,
    /// Whether names can have all characters that XML allows. Jericho does not know a few.
    is_xml: bool,
    /// Whether this is a document inside another, which has marks for its attributes there.
    has_marks: bool,
    /// The attributes of the start tag returned last.
    pub attributes: Vec<Attribute>,
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            input,
            position: 0,
            waiting: None,
            in_script: false,
            missing: Vec::new(),
            declaration_ends: None,
            is_xml: false,
            has_marks: false,
            attributes: Vec::new(),
        }
    }

    /// Reads XML.
    pub fn for_xml(self, is_xml: bool) -> Self {
        Self { is_xml, ..self }
    }

    /// Reads a document inside another, where a mark such as `[#$tu2]` can be in a tag.
    pub fn with_marks(self, has_marks: bool) -> Self {
        Self { has_marks, ..self }
    }

    fn is_name_start(&self, c: char) -> bool {
        is_name_start(c) || (self.is_xml && is_xml_name_start(c))
    }

    fn is_name(&self, c: char) -> bool {
        is_name(c) || (self.is_xml && is_xml_name(c))
    }

    fn bytes(&self) -> &'a [u8] {
        self.input.as_bytes()
    }

    fn find(&mut self, closing: &'static str, from: usize) -> Option<usize> {
        if self.missing.contains(&closing) {
            return None;
        }
        let found = memmem::find(&self.bytes()[from..], closing.as_bytes());
        if found.is_none() {
            self.missing.push(closing);
        }
        found.map(|at| from + at)
    }

    /// The special token at `at`, where there is `<` or `&`.
    fn token_at(&mut self, at: usize) -> Option<(Token<'a>, usize)> {
        if self.bytes()[at] == b'&' {
            let reference = reference::read(self.input, at, false)?;
            let token = Token::Reference(at..reference.end, reference.character);
            return Some((token, reference.end));
        }
        let tag = self.tag_at(at)?;
        Some((Token::Tag(tag), tag.end))
    }

    fn tag_at(&mut self, at: usize) -> Option<Tag<'a>> {
        let bytes = self.bytes();
        let rest = &bytes[at + 1..];
        if self.in_script {
            if starts_with(rest, b"/script") {
                // Even if this turns out not to be a tag.
                self.in_script = false;
            } else {
                return self.server_tag_at(at);
            }
        }
        match rest.first()? {
            b'/' => self.end_tag(at),
            b'!' => self.declaration(at),
            b'?' => self.instruction(at),
            b'%' | b'\\' => self.server_tag_at(at),
            _ => {
                let name = self.name_at(at + 1)?;
                self.attributes.clear();
                let end = self.read_attributes(at + 1 + name.len(), b">")?;
                let end = end + memchr(b'>', &bytes[end..])? + 1;
                let tag = self.tag(TagKind::Start, name, at, end);
                self.in_script = tag.is_named("script") && !tag.is_self_closing(self.input);
                Some(tag)
            }
        }
    }

    fn tag(&self, kind: TagKind, name: &'a str, start: usize, end: usize) -> Tag<'a> {
        Tag {
            kind,
            name,
            start,
            end,
        }
    }

    fn name_at(&self, at: usize) -> Option<&'a str> {
        let rest = &self.input[at..];
        if !rest.chars().next().is_some_and(|c| self.is_name_start(c)) {
            return None;
        }
        let length = rest.find(|c| !self.is_name(c)).unwrap_or(rest.len());
        Some(&rest[..length])
    }

    fn end_tag(&mut self, at: usize) -> Option<Tag<'a>> {
        let name = self.name_at(at + 2)?;
        let after = &self.input[at + 2 + name.len()..];
        let closing = after.trim_start_matches(is_whitespace);
        let end = at + 2 + name.len() + after.len() - closing.len();
        closing
            .starts_with('>')
            .then(|| self.tag(TagKind::End, name, at, end + 1))
    }

    /// A tag starting with `<!`.
    fn declaration(&mut self, at: usize) -> Option<Tag<'a>> {
        let bytes = self.bytes();
        let rest = &bytes[at + 1..];
        let mut special = |name: &'static str, kind, closing: &'static str| {
            let end = self.find(closing, at + 1 + name.len())? + closing.len();
            Some(self.tag(kind, name, at, end))
        };
        if rest.starts_with(b"!--") {
            return special("!--", TagKind::Comment, "-->");
        }
        if starts_with(rest, b"![cdata[") {
            return special("![cdata[", TagKind::Cdata, "]]>");
        }
        let name = self.name_at(at + 2)?;
        let is = |known: &str| name.eq_ignore_ascii_case(known);
        let doctype = is("doctype");
        if !doctype
            && !["element", "attlist", "entity", "notation"]
                .into_iter()
                .any(is)
        {
            return None;
        }
        let content = at + 2 + name.len();
        if let Some(ends) = &self.declaration_ends
            && !ends[content].exists(doctype)
        {
            return None;
        }
        let mut state = DeclarationState::default();
        let length = bytes[content..].iter().position(|&byte| {
            let ends = byte == b'>' && state == DeclarationState::default();
            state = state.after(byte, doctype);
            ends
        });
        let Some(length) = length else {
            self.declaration_ends = Some(declaration_ends(bytes));
            return None;
        };
        let name = &self.input[at + 1..content];
        Some(self.tag(TagKind::Other, name, at, content + length + 1))
    }

    /// A tag starting with `<?`.
    fn instruction(&mut self, at: usize) -> Option<Tag<'a>> {
        let name = self.name_at(at + 2)?;
        let after_name = at + 2 + name.len();
        self.attributes.clear();
        let declaration = name.eq_ignore_ascii_case("xml");
        let attributes_end = match declaration {
            true => self.read_attributes(after_name, b"?>"),
            false => None,
        };
        let kind = match attributes_end {
            Some(_) => TagKind::Other,
            None => TagKind::ProcessingInstruction,
        };
        let end = self.find("?>", attributes_end.unwrap_or(after_name))? + 2;
        Some(self.tag(kind, &self.input[at + 1..after_name], at, end))
    }

    fn server_tag_at(&mut self, at: usize) -> Option<Tag<'a>> {
        let rest = &self.bytes()[at + 1..];
        let mut special = |name: &'static str, closing: &'static str| {
            let end = self.find(closing, at + 1 + name.len())? + closing.len();
            Some(self.tag(TagKind::Other, name, at, end))
        };
        if rest.starts_with(b"%--")
            && let Some(comment) = special("%--", "--%>")
        {
            return Some(comment);
        }
        if rest.starts_with(b"%") {
            return special("%", "%>");
        }
        match rest.starts_with(b"\\%") {
            true => special("\\%", "%>"),
            false => None,
        }
    }

    /// Reads attributes up to `closing` and returns where they end, or nothing if
    /// this is not a tag after all.
    fn read_attributes(&mut self, from: usize, closing: &'static [u8]) -> Option<usize> {
        enum State {
            AfterTagName,
            Between,
            InName { start: usize },
            AfterName(Range<usize>),
            BeforeValue(Range<usize>),
            InValue { name: Range<usize>, start: usize },
        }
        let bytes = self.bytes();
        let mut state = State::AfterTagName;
        let mut quote = b' ';
        let mut errors = 0;
        let mut end = from;
        let mut at = from;
        loop {
            let rest = &bytes[at..];
            // An empty tag ends at its slash.
            let mut last =
                rest.starts_with(closing) || (closing == b">" && rest.starts_with(b"/>"));
            if rest.first()? == &b'<'
                && let Some(tag) = self.server_tag_at(at)
            {
                if let State::BeforeValue(name) = state {
                    quote = b' ';
                    state = State::InValue { name, start: at };
                }
                at = tag.end;
                end = tag.end;
                continue;
            }
            let c = match rest[0] {
                byte if byte.is_ascii() => byte as char,
                _ => self.input[at..].chars().next()?,
            };
            if let (State::Between, true, Some(length)) =
                (&state, self.has_marks, marker_length(rest))
            {
                // The document around this one has an attribute there.
                state = State::InName { start: at };
                at += length;
                continue;
            }
            let mut error = || {
                errors += 1;
                errors <= MAX_ERRORS
            };
            state = match state {
                State::AfterTagName if last => State::AfterTagName,
                State::AfterTagName if is_whitespace(c) => State::Between,
                State::AfterTagName => return None,
                State::Between if last => State::Between,
                State::Between if is_whitespace(c) => {
                    quote = b' ';
                    State::Between
                }
                State::Between => {
                    if c == '<' || (!self.is_name_start(c) && !error()) {
                        return None;
                    }
                    State::InName { start: at }
                }
                State::InName { start } if last || c == '=' || is_whitespace(c) => {
                    let name = start..at;
                    if last {
                        end = at;
                        self.attributes.push(Attribute {
                            name,
                            value: None,
                            quoted: false,
                        });
                        State::Between
                    } else if c == '=' {
                        State::BeforeValue(name)
                    } else {
                        State::AfterName(name)
                    }
                }
                State::InName { start } => {
                    if c == '<' || (!self.is_name(c) && !error()) {
                        return None;
                    }
                    State::InName { start }
                }
                State::AfterName(name) if !last && c == '=' => State::BeforeValue(name),
                State::AfterName(name) if !last && is_whitespace(c) => State::AfterName(name),
                State::AfterName(name) => {
                    // A server tag may have followed the name.
                    end = end.max(name.end);
                    self.attributes.push(Attribute {
                        name,
                        value: None,
                        quoted: false,
                    });
                    state = State::Between;
                    if last {
                        return Some(end);
                    }
                    continue;
                }
                State::BeforeValue(name) if last => {
                    end = at;
                    self.attributes.push(Attribute {
                        name,
                        value: Some(at..at),
                        quoted: false,
                    });
                    State::Between
                }
                State::BeforeValue(name) if is_whitespace(c) => State::BeforeValue(name),
                State::BeforeValue(_) if c == '<' => return None,
                State::BeforeValue(name) => {
                    let quoted = matches!(c, '"' | '\'');
                    quote = if quoted { c as u8 } else { b' ' };
                    State::InValue {
                        name,
                        start: at + usize::from(quoted),
                    }
                }
                State::InValue { name, start } if quote != b' ' => {
                    if c != quote as char {
                        // Nothing but the quote ends the value; server tags may contain it.
                        at += c.len_utf8();
                        at += memchr2(quote, b'<', &bytes[at..])?;
                        state = State::InValue { name, start };
                        continue;
                    }
                    last = false;
                    end = at + 1;
                    self.attributes.push(Attribute {
                        name,
                        value: Some(start..at),
                        quoted: true,
                    });
                    State::Between
                }
                State::InValue { name, start } if last || is_whitespace(c) => {
                    end = at;
                    self.attributes.push(Attribute {
                        name,
                        value: Some(start..at),
                        quoted: false,
                    });
                    State::Between
                }
                State::InValue { .. } if c == '<' => return None,
                value @ State::InValue { .. } => value,
            };
            if last {
                return Some(end);
            }
            at += c.len_utf8();
        }
    }
}

impl<'a> Iterator for Parser<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        if let Some(token) = self.waiting.take() {
            return Some(token);
        }
        let start = self.position;
        let mut from = start;
        loop {
            let rest = &self.bytes()[from..];
            let found = match self.in_script {
                true => memchr(b'<', rest),
                false => memchr2(b'<', b'&', rest),
            };
            let Some(found) = found else {
                self.position = self.input.len();
                return (start < self.position).then(|| Token::Text(start..self.position));
            };
            let at = from + found;
            let Some((token, end)) = self.token_at(at) else {
                from = at + 1;
                continue;
            };
            self.position = end;
            if start == at {
                return Some(token);
            }
            self.waiting = Some(token);
            return Some(Token::Text(start..at));
        }
    }
}

/// Whether a declaration can end at a place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct DeclarationState {
    quoted: bool,
    /// In the internal subset of a document type.
    bracketed: bool,
}

impl DeclarationState {
    fn after(self, byte: u8, doctype: bool) -> Self {
        let Self { quoted, bracketed } = self;
        match byte {
            b'"' => Self {
                quoted: !quoted,
                bracketed,
            },
            b'[' if !quoted => Self {
                quoted,
                bracketed: doctype,
            },
            b']' if !quoted => Self {
                quoted,
                bracketed: false,
            },
            _ => self,
        }
    }

    fn index(self) -> usize {
        usize::from(self.quoted) + 2 * usize::from(self.bracketed)
    }
}

/// Whether a declaration ends if its content begins here.
#[derive(Debug, Clone, Copy, Default)]
struct DeclarationEnd {
    doctype: bool,
    other: bool,
}

impl DeclarationEnd {
    fn exists(self, doctype: bool) -> bool {
        match doctype {
            true => self.doctype,
            false => self.other,
        }
    }
}

/// Reads the input backwards, so that many declarations without an end do not each
/// take a search through the rest of it.
fn declaration_ends(bytes: &[u8]) -> Vec<DeclarationEnd> {
    let states = [(false, false), (true, false), (false, true), (true, true)]
        .map(|(quoted, bracketed)| DeclarationState { quoted, bracketed });
    let mut result = vec![DeclarationEnd::default(); bytes.len() + 1];
    let mut ends = [[false; 4]; 2];
    for (at, &byte) in bytes.iter().enumerate().rev() {
        for (doctype, ends) in [false, true].into_iter().zip(&mut ends) {
            let later = *ends;
            *ends = states.map(|state| {
                (byte == b'>' && state == DeclarationState::default())
                    || later[state.after(byte, doctype).index()]
            });
        }
        result[at] = DeclarationEnd {
            other: ends[0][0],
            doctype: ends[1][0],
        };
    }
    result
}

/// The length of the mark of an attribute, if `text` begins with one.
fn marker_length(text: &[u8]) -> Option<usize> {
    let number = text.strip_prefix(UNIT_MARKER.as_bytes())?;
    let digits = number.iter().take_while(|b| b.is_ascii_digit()).count();
    (digits > 0 && number.get(digits) == Some(&b']')).then_some(UNIT_MARKER.len() + digits + 1)
}

/// Whitespace as HTML 4 defines it, with the zero width space.
pub fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\r' | '\t' | '\u{c}' | '\u{200b}')
}

pub fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '_' | ':') || (!c.is_ascii() && is_letter(c))
}

pub fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '.' | '-' | '_' | ':')
        || (!c.is_ascii() && (is_letter(c) || c.is_numeric()))
}

pub fn is_xml_name_start(c: char) -> bool {
    matches!(
        c,
        'a'..='z'
            | 'A'..='Z'
            | '_'
            | ':'
            | '\u{c0}'..='\u{d6}'
            | '\u{d8}'..='\u{f6}'
            | '\u{f8}'..='\u{2ff}'
            | '\u{370}'..='\u{37d}'
            | '\u{37f}'..='\u{1fff}'
            | '\u{200c}'..='\u{200d}'
            | '\u{2070}'..='\u{218f}'
            | '\u{2c00}'..='\u{2fef}'
            | '\u{3001}'..='\u{d7ff}'
            | '\u{f900}'..='\u{fdcf}'
            | '\u{fdf0}'..='\u{fffd}'
            | '\u{10000}'..='\u{effff}'
    )
}

pub fn is_xml_name(c: char) -> bool {
    let others = matches!(c, '0'..='9' | '-' | '.' | '\u{b7}');
    others || is_xml_name_start(c) || matches!(c, '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

/// Java looks at UTF-16 units, so letters beyond the first plane are not letters.
fn is_letter(c: char) -> bool {
    c.is_alphabetic() && c <= '\u{ffff}'
}

/// Whether `text` starts with `prefix`, which is in lower case.
fn starts_with(text: &[u8], prefix: &[u8]) -> bool {
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: &str) -> Vec<String> {
        Parser::new(input)
            .map(|token| match token {
                Token::Text(span) => format!("text {}", &input[span]),
                Token::Reference(span, _) => format!("reference {}", &input[span]),
                Token::Tag(tag) => format!("{:?} {}", tag.kind, &input[tag.span()]),
            })
            .collect()
    }

    fn attributes(input: &str) -> Vec<(&str, Option<&str>)> {
        let mut parser = Parser::new(input);
        let Some(Token::Tag(tag)) = parser.next() else {
            panic!("no tag in {input}")
        };
        assert_eq!(tag.end, input.len());
        let attributes = parser.attributes.iter();
        attributes
            .map(|a| (&input[a.name.clone()], a.value.clone().map(|v| &input[v])))
            .collect()
    }

    #[test]
    fn splits_text_and_tags() {
        assert_eq!(
            tokens("a <b>c &amp; d</b >"),
            [
                "text a ",
                "Start <b>",
                "text c ",
                "reference &amp;",
                "text  d",
                "End </b >"
            ]
        );
    }

    #[test]
    fn what_only_looks_like_a_tag_is_text() {
        for text in [
            "a < b", "<", "</", "<!", "</b x>", "<3>", "<a b='c", "<#if x>", "<?=1?>",
        ] {
            assert_eq!(tokens(text), [format!("text {text}")], "{text}");
        }
        assert_eq!(tokens("<!-- <b>"), ["text <!-- ", "Start <b>"]);
    }

    #[test]
    fn special_tags() {
        assert_eq!(
            tokens("<!DOCTYPE a [<!ENTITY b \">\">]><!-- <i> --><![CDATA[<b>]]><?php echo '>' ?>"),
            [
                "Other <!DOCTYPE a [<!ENTITY b \">\">]>",
                "Comment <!-- <i> -->",
                "Cdata <![CDATA[<b>]]>",
                "ProcessingInstruction <?php echo '>' ?>",
            ]
        );
        assert_eq!(
            tokens("<%-- %> --%><% a > b %><?xml version='1.0'?>"),
            [
                "Other <%-- %> --%>",
                "Other <% a > b %>",
                "Other <?xml version='1.0'?>"
            ]
        );
    }

    #[test]
    fn scripts_contain_no_tags() {
        assert_eq!(
            tokens("<script>if (a<b && c) '<b>'</SCRIPT><b>"),
            [
                "Start <script>",
                "text if (a<b && c) '<b>'",
                "End </SCRIPT>",
                "Start <b>"
            ]
        );
        assert_eq!(tokens("<script/><b>"), ["Start <script/>", "Start <b>"]);
    }

    #[test]
    fn attributes_in_every_style() {
        assert_eq!(
            attributes("<a b=\"1 > 2\" c='3' d=4 e f = 5 g=>"),
            [
                ("b", Some("1 > 2")),
                ("c", Some("3")),
                ("d", Some("4")),
                ("e", None),
                ("f", Some("5")),
                ("g", Some("")),
            ]
        );
        assert_eq!(attributes("<a b=c/>"), [("b", Some("c"))]);
        assert_eq!(
            attributes("<a b='1'c='2' />"),
            [("b", Some("1")), ("c", Some("2"))]
        );
    }

    #[test]
    fn server_tags_inside_attributes() {
        assert_eq!(
            attributes("<a b=\"<%= \"x\" %>\" c=<%= y > z %>>"),
            [("b", Some("<%= \"x\" %>")), ("c", Some("<%= y > z %>"))]
        );
    }

    #[test]
    fn unfinished_comments_are_searched_once() {
        let input = "<!--".repeat(200_000);
        assert_eq!(tokens(&input).len(), 1);
    }
}
