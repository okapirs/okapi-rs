//! The content of a `<source>` or `<target>`: segments and what is between them.
//!
//! Which codes are a pair depends on their types and ids, and the ids of codes can change when
//! texts are joined. All of that is as in Okapi, since the XLIFF shows it.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use okapi_core::CodeKind;

/// How many codes a text can have. Okapi has the same limit, and what is done here for each
/// code depends on the others.
const MAX_CODES: usize = 6127;

/// The type of codes that say nothing about it.
const NO_TYPE: &str = "null";

/// An inline element, or a part of one with text in the middle of it.
#[derive(Debug, Clone)]
pub(super) struct Code<'x> {
    /// Byte offset in [`Fragment::text`].
    pub offset: usize,
    pub kind: CodeKind,
    /// Which codes belong together.
    pub id: i32,
    /// The id in the document, if it is another.
    pub original_id: Option<Cow<'x, str>>,
    pub code_type: Cow<'x, str>,
    /// The start tag to write for a `<mrk>` that says something about its text, without `<` and
    /// `>`. Both codes have it.
    pub mark: Option<Rc<str>>,
    /// Whether the XLIFF has the mark, both its start and its end.
    pub is_marked: bool,
    /// What the translator sees.
    pub data: Cow<'x, str>,
    /// Where the markup is in the document.
    pub span: Range<usize>,
    /// Where the element begins that ends here, if there are other parts of the text in it.
    pub closes: Option<usize>,
    /// The same for one that begins here. In the middle of an element, there are both.
    pub opens: Option<usize>,
    /// Whether the partner is in the same text.
    pub is_paired: bool,
}

impl<'x> Code<'x> {
    pub fn new(kind: CodeKind, id: i32, code_type: Option<Cow<'x, str>>) -> Self {
        Self {
            offset: 0,
            kind,
            id,
            original_id: None,
            code_type: code_type.unwrap_or(NO_TYPE.into()),
            mark: None,
            is_marked: false,
            data: "".into(),
            span: 0..0,
            closes: None,
            opens: None,
            is_paired: false,
        }
    }

    /// The [`Self::mark`] if the XLIFF has it and no id.
    pub fn written_mark(&self) -> Option<&str> {
        self.mark.as_deref().filter(|_| self.is_marked)
    }

    /// The id that the XLIFF has, or the tag of a mark.
    pub fn written_id(&self) -> Cow<'_, str> {
        if let Some(mark) = self.written_mark() {
            return Cow::Borrowed(mark);
        }
        match &self.original_id {
            Some(id) => Cow::Borrowed(id),
            None => Cow::Owned(self.id.to_string()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Fragment<'x> {
    pub text: String,
    /// In order.
    pub codes: Vec<Code<'x>>,
    /// The largest id so far.
    last_id: i32,
    /// Whether pairs have to be looked for. Okapi does not always do that again for new codes.
    pub is_unbalanced: bool,
}

/// What an attempt to pair codes knows about each one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Partner {
    Unknown {
        has_id: bool,
    },
    Found,
    /// It got the id of a code that it does not form a pair with.
    Unlikely,
}

impl<'x> Fragment<'x> {
    /// One whose pairs have to be looked for, whatever codes it gets.
    pub fn unbalanced() -> Self {
        Self {
            is_unbalanced: true,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.codes.is_empty()
    }

    /// Appends a code, which gets an id if it has none.
    pub fn push(&mut self, mut code: Code<'x>) -> Result<(), String> {
        if self.codes.len() == MAX_CODES {
            return Err(format!("a text has more than {MAX_CODES} inline codes"));
        }
        code.offset = self.text.len();
        code.is_paired = code.kind != CodeKind::Placeholder;
        self.is_unbalanced |= code.is_paired && code.id == -1;
        if code.kind != CodeKind::Close {
            if code.id == -1 {
                self.last_id = self.last_id.wrapping_add(1);
                code.id = self.last_id;
            }
            self.last_id = self.last_id.max(code.id);
        }
        if code.original_id.as_deref().is_some_and(|id| {
            id.is_empty() || (code.closes.is_none() && *id == *code.id.to_string())
        }) {
            code.original_id = None;
        }
        self.codes.push(code);
        Ok(())
    }

    /// Appends the text with the data of its codes.
    pub fn write_with_data(&self, output: &mut String) {
        let mut copied = 0;
        for code in &self.codes {
            output.push_str(&self.text[copied..code.offset]);
            output.push_str(&code.data);
            copied = code.offset;
        }
        output.push_str(&self.text[copied..]);
    }

    /// Finds out which codes are pairs. Closing codes can get the id of their partner.
    pub fn balance(&mut self) {
        if self.codes.is_empty() || !std::mem::take(&mut self.is_unbalanced) {
            return;
        }
        let codes = &mut self.codes;
        self.last_id = codes.iter().fold(0, |last, code| last.max(code.id));
        for code in &mut *codes {
            code.is_paired = false;
        }
        let known = codes.iter().map(|code| Partner::Unknown {
            has_id: code.id != -1,
        });
        let mut partners: Vec<_> = known.collect();
        for index in 0..codes.len() {
            let (id, kind) = (codes[index].id, codes[index].kind);
            match kind {
                CodeKind::Placeholder => {}
                CodeKind::Open => {
                    let same = (index + 1..codes.len()).find(|&other| {
                        let code = &codes[other];
                        code.kind == CodeKind::Close
                            && code.id == id
                            && partners[other] != Partner::Found
                            && code.code_type == codes[index].code_type
                    });
                    let (partner, is_paired) = match same {
                        Some(same) => (Some(same), true),
                        None => likely_partner(codes, &partners, index),
                    };
                    if let Some(partner) = partner {
                        codes[partner].id = id;
                        partners[partner] = match is_paired {
                            true => Partner::Found,
                            false => Partner::Unlikely,
                        };
                        codes[partner].is_paired = is_paired;
                    }
                    codes[index].is_paired = is_paired;
                }
                CodeKind::Close => {
                    if partners[index] == (Partner::Unknown { has_id: false }) {
                        self.last_id = self.last_id.wrapping_add(1);
                        codes[index].id = self.last_id;
                    }
                }
            }
        }
        self.balance_marks();
    }

    /// Finds out which marks can be written as such. One end can be in another segment, or be
    /// taken for the partner of another code.
    fn balance_marks(&mut self) {
        let mut open = Vec::new();
        for index in 0..self.codes.len() {
            let code = &mut self.codes[index];
            code.is_marked = false;
            if code.mark.is_none() {
                continue;
            }
            if code.opens.is_some() {
                open.push(index);
            } else if let Some(start) =
                open.pop_if(|start| self.codes[*start].opens == self.codes[index].closes)
            {
                let is_paired = self.codes[start].is_paired || self.codes[index].is_paired;
                self.codes[start].is_marked = is_paired;
                self.codes[index].is_marked = is_paired;
            }
        }
    }

    /// Appends `other`. Its codes get other ids if they have to.
    pub fn append(&mut self, other: &mut Self) {
        other.balance();
        let start = self.text.len();
        self.text.push_str(&other.text);
        if other.codes.is_empty() {
            return;
        }
        let before = self.last_id;
        let mut last = before;
        let mut next = other.last_id.wrapping_add(before);
        let mut is_shifted = false;
        for code in &other.codes {
            let mut code = code.clone();
            code.offset += start;
            if code.kind == CodeKind::Close {
                code.id = -1;
            } else if code.id < 0 {
                next = next.wrapping_add(1);
                code.id = next;
                last = last.max(code.id);
            } else if is_shifted || code.id <= before {
                code.id = code.id.wrapping_add(before);
                last = last.max(code.id);
                is_shifted = true;
            }
            self.codes.push(code);
        }
        self.last_id = last;
        self.is_unbalanced = true;
    }

    /// Whether the text and the data of all codes are the same.
    fn resembles(&self, other: &Self) -> bool {
        // A code without a partner looks like a placeholder.
        let look = |code: &Code<'_>| (code.offset, code.is_paired.then_some(code.kind));
        let same = |(a, b): (&Code<'_>, &Code<'_>)| look(a) == look(b) && a.data == b.data;
        self.text == other.text
            && self.codes.len() == other.codes.len()
            && self.codes.iter().zip(&other.codes).all(same)
    }

    /// Whether nothing but whitespace is in it.
    fn is_blank(&self) -> bool {
        self.codes.is_empty() && self.text.chars().all(|c| c <= ' ')
    }

    fn ends_with_space(&self) -> bool {
        let last = self.codes.last().map_or(0, |code| code.offset);
        self.text.ends_with(' ') && last < self.text.len()
    }

    /// Makes one space of all whitespace in a row. `after_space` says whether there is some
    /// before the text, and the result whether there is some at the end.
    fn collapse(&mut self, mut after_space: bool) -> bool {
        const fn is_space(byte: u8) -> bool {
            matches!(byte, b' ' | b'\t' | b'\n')
        }
        let mut codes = self.codes.iter_mut().peekable();
        let mut output = String::new();
        let mut copied = 0;
        let bytes = self.text.as_bytes();
        for (at, &byte) in bytes.iter().enumerate() {
            while let Some(code) = codes.next_if(|code| code.offset == at) {
                // Relative to what is dropped so far.
                code.offset = output.len() + at - copied;
                after_space = false;
            }
            let is_dropped = is_space(byte) && after_space;
            if is_dropped || (is_space(byte) && byte != b' ') {
                output.push_str(&self.text[copied..at]);
                if !is_dropped {
                    output.push(' ');
                }
                copied = at + 1;
            }
            after_space = is_space(byte);
        }
        let end = output.len() + bytes.len() - copied;
        for code in codes {
            code.offset = end;
            after_space = false;
        }
        if copied > 0 {
            output.push_str(&self.text[copied..]);
            self.text = output;
        }
        after_space
    }
}

/// Looks for a closing code that could belong to the opening one at `index`, among those of the
/// same type. The second value says whether the two are a pair.
fn likely_partner(codes: &[Code<'_>], partners: &[Partner], index: usize) -> (Option<usize>, bool) {
    let mut candidate = None;
    // How many elements are open, and how many of this type.
    let (mut open, mut open_alike) = (1, 1);
    let mut is_overlapping = false;
    for (other, code) in codes.iter().enumerate().skip(index + 1) {
        let step = match code.kind {
            CodeKind::Open => 1,
            CodeKind::Close => -1,
            CodeKind::Placeholder => continue,
        };
        open += step;
        if code.code_type != codes[index].code_type {
            is_overlapping |= open == 0;
            continue;
        }
        open_alike += step;
        if step > 0 {
            continue;
        }
        let fits = open_alike == 0 && partners[other] != Partner::Found;
        if is_overlapping {
            if fits {
                return (Some(other), false);
            }
        } else if open == 0 {
            if fits {
                return (Some(other), true);
            }
            is_overlapping = true;
        } else if open > 0 {
            if fits {
                candidate = Some(other);
            }
        } else if candidate.is_some() {
            break;
        } else if fits {
            return (Some(other), false);
        } else {
            is_overlapping = true;
        }
    }
    (candidate, false)
}

#[derive(Debug, Clone, Default)]
pub(super) struct Segment<'x> {
    pub fragment: Fragment<'x>,
    /// What is between segments has none.
    pub id: Option<Cow<'x, str>>,
    /// The start tag of the `<mrk>`, if there is one.
    pub start: Range<usize>,
    /// Where the `<mrk>` ends.
    pub end: usize,
}

/// The content of a `<source>` or `<target>`.
#[derive(Debug, Clone)]
pub(super) struct Container<'x> {
    pub parts: Vec<Segment<'x>>,
    /// Whether it had segments, even if there is only one now.
    pub is_segmented: bool,
    ids: HashSet<Cow<'x, str>>,
    /// The number for a segment without an id.
    next_id: i32,
}

impl Default for Container<'_> {
    fn default() -> Self {
        Self::of(Fragment::default())
    }
}

impl<'x> Container<'x> {
    /// A text without segments, which is one itself.
    pub fn of(fragment: Fragment<'x>) -> Self {
        Self {
            parts: vec![Segment {
                fragment,
                id: Some("0".into()),
                start: 0..0,
                end: 0,
            }],
            is_segmented: false,
            ids: HashSet::new(),
            next_id: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.iter().all(|part| part.fragment.is_empty())
    }

    pub fn has_segment(&self, id: &str) -> bool {
        match self.is_segmented {
            true => self.ids.contains(id),
            false => id == "0",
        }
    }

    /// Appends what is between two segments, before the first or after the last.
    pub fn push_text(&mut self, mut fragment: Fragment<'x>) {
        if fragment.is_empty() {
            return;
        }
        match self.parts.last_mut() {
            // As long as there is no segment, all of it is one.
            Some(last) if !self.is_segmented && last.fragment.is_empty() => {
                last.fragment.append(&mut fragment);
            }
            _ => self.parts.push(Segment {
                fragment,
                ..Segment::default()
            }),
        }
    }

    pub fn push_segment(
        &mut self,
        fragment: Fragment<'x>,
        id: Option<Cow<'x, str>>,
        start: Range<usize>,
        end: usize,
    ) {
        if !std::mem::replace(&mut self.is_segmented, true) {
            // What came before is not one after all.
            match self.parts.first_mut() {
                Some(first) if !first.fragment.is_empty() => first.id = None,
                _ => self.parts.clear(),
            }
        }
        let id = id.filter(|id| !id.is_empty() && !self.ids.contains(id));
        let id = id.unwrap_or_else(|| self.next_id.to_string().into());
        if let Ok(number) = id.parse::<i32>() {
            self.next_id = self.next_id.max(number.saturating_add(1));
        }
        self.ids.insert(id.clone());
        self.parts.push(Segment {
            fragment,
            id: Some(id),
            start,
            end,
        });
    }

    /// Gives closing codes the ids of the opening ones in other parts.
    pub fn match_ids(&mut self) {
        let is_closing =
            |code: &Code<'_>| code.kind == CodeKind::Close && code.original_id.is_some();
        let after_first = self.parts.iter().skip(1);
        if !after_first
            .clone()
            .any(|part| part.fragment.codes.iter().any(is_closing))
        {
            return;
        }
        self.balance();
        let codes = self.parts.iter().flat_map(|part| &part.fragment.codes);
        let opening = codes.filter(|code| code.kind == CodeKind::Open);
        let ids = opening.filter_map(|code| Some((code.original_id.clone()?, code.id)));
        let ids: HashMap<_, _> = ids.collect();
        for Segment { fragment, .. } in self.parts.iter_mut().skip(1) {
            for code in fragment.codes.iter_mut().filter(|code| is_closing(code)) {
                if let Some(&id) = code.original_id.as_ref().and_then(|id| ids.get(id)) {
                    code.id = id;
                    fragment.is_unbalanced = true;
                }
            }
        }
    }

    /// Finds the pairs in each part.
    pub fn balance(&mut self) {
        for part in &mut self.parts {
            part.fragment.balance();
        }
    }

    /// Everything as one text.
    pub fn joined(&mut self) -> Fragment<'x> {
        if let [part] = self.parts.as_mut_slice() {
            part.fragment.balance();
            return part.fragment.clone();
        }
        self.appended()
    }

    /// All parts in a new text, in which even the codes of a single one get other ids.
    fn appended(&mut self) -> Fragment<'x> {
        let mut joined = Fragment::default();
        for part in &mut self.parts {
            joined.append(&mut part.fragment);
        }
        joined.balance();
        joined
    }

    /// Whether this is `source` with segments.
    pub fn is_segmented_form_of(&mut self, source: &mut Self) -> bool {
        let [whole] = source.parts.as_mut_slice() else {
            return false;
        };
        let has_no_codes = |part: &Segment<'_>| part.fragment.codes.is_empty();
        if self.parts.iter().all(has_no_codes) {
            let mut rest = whole.fragment.text.as_str();
            let mut parts = self.parts.iter().map(|part| part.fragment.text.as_str());
            let is_start = parts.all(|part| {
                rest.strip_prefix(part).is_some_and(|other| {
                    rest = other;
                    true
                })
            });
            return is_start && rest.is_empty() && has_no_codes(whole);
        }
        whole.fragment.balance();
        // Even a single part gets other ids.
        let mut joined = Fragment::default();
        for part in &mut self.parts {
            joined.append(&mut part.fragment);
        }
        if joined.codes.len() > MAX_CODES {
            return false;
        }
        joined.balance();
        joined.resembles(&whole.fragment)
    }

    /// Removes whitespace that is only there for the layout.
    pub fn unwrap(&mut self) {
        let mut after_space = true;
        for index in 0..self.parts.len() {
            let next = self.parts.get(index + 1);
            let is_before_text = next.is_some_and(|part| part.id.is_none());
            let part = &mut self.parts[index];
            after_space = part.fragment.collapse(after_space);
            if part.id.is_some() && is_before_text && part.fragment.is_blank() {
                after_space = false;
            }
        }
        let is_kept = |part: &Segment<'_>| part.id.is_some() || !part.fragment.is_empty();
        self.parts.retain(is_kept);
        let mut is_trimmed = false;
        for index in (0..self.parts.len()).rev() {
            let is_last = index + 1 == self.parts.len();
            let part = &mut self.parts[index];
            if (is_last || part.id.is_some()) && part.fragment.ends_with_space() {
                part.fragment.text.pop();
                is_trimmed = true;
                if !part.fragment.is_empty() {
                    break;
                }
                if part.id.is_none() {
                    self.parts.pop();
                }
            } else if is_trimmed || !part.fragment.is_empty() {
                break;
            }
        }
    }

    /// Makes one text of all segments.
    pub fn join(&mut self) {
        if self.is_segmented {
            *self = Self::of(self.appended());
        }
    }
}
