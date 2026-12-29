//! What a paragraph consists of.

use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

use crate::numbering::ParagraphList;
use crate::properties::{self, Fonts, Property, Value};
use crate::source::{Origin, Source};
use crate::symbols::{Namespace, Symbol};
use crate::tokens::Tokens;

/// A paragraph, or a phonetic guide or its base.
#[derive(Debug, Default)]
pub(crate) struct Block<'t> {
    /// Begins and ends with markup, those of the paragraph itself.
    pub chunks: Vec<Chunk<'t>>,
    pub namespace: Namespace,
    pub optimisation: Optimisation,
    /// Whether the end of the paragraph is deleted, so that the next one belongs to it.
    pub joins_next: bool,
    /// What was moved to another place, if the paragraph was.
    pub moved: Option<Moved>,
    /// Tokens after the paragraph that a field in it already went through.
    pub deferred: Vec<usize>,
    /// The tokens it consists of.
    pub region: Range<usize>,
    /// The token after its start and its properties.
    pub head: usize,
    /// Whether something visible that had no code is no longer where it was, since the end of
    /// a paragraph before it is deleted.
    pub is_displaced: bool,
    /// Whether tokens of this and other paragraphs are mixed.
    pub is_scattered: bool,
    /// The run at the start of the next paragraph that this one has as well, since a field
    /// ends there.
    pub claimed: Option<Range<usize>>,
    /// The run in it that the paragraph before it has for that reason.
    pub missing: Option<Range<usize>>,
    /// The paragraphs before it whose ends are deleted, without what is in them.
    pub emptied: Source,
    pub list: ParagraphList,
}

/// How far text that was moved away goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moved {
    Paragraph,
    Row,
    Table,
}

/// Whether properties that all text of a paragraph has go to the paragraph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Optimisation {
    #[default]
    None,
    Always,
    /// Not if any text has a style.
    WithoutStyles,
}

// Most of them are runs, so nothing is lost with the size of one.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum Chunk<'t> {
    Markup(Source),
    Run(Run<'t>),
    Container(Container<'t>),
}

/// A link or something else with text inside.
#[derive(Debug)]
pub(crate) struct Container<'t> {
    pub name: &'t str,
    pub namespace: Namespace,
    pub chunks: Vec<Chunk<'t>>,
    /// Everything before and after the chunks.
    pub start: Source,
    pub end: Source,
}

/// Text with the same formatting.
#[derive(Debug, Default)]
pub(crate) struct Run<'t> {
    /// The formatting of its own, as far as it makes a difference.
    pub direct: Vec<Property>,
    /// That of the run itself. No formatting in DrawingML is not the same as none in Word.
    pub namespace: Namespace,
    pub style: Option<Symbol>,
    /// The formatting it would have without its own.
    pub inherited: Rc<[Property]>,
    pub fonts: Fonts,
    pub is_hidden: bool,
    pub body: Vec<Piece<'t>>,
    pub nested: Vec<Nested<'t>>,
    /// Whether anything is nested, even without text.
    pub has_nested: bool,
    pub has_field: bool,
    pub origin: Option<Box<Origin>>,
    /// All tokens of it.
    pub whole: Source,
    /// Tokens between this and the text before or after it that make no difference for
    /// the text.
    pub before: Source,
    pub after: Source,
    /// Those of other paragraphs that a field at the start of the run goes through.
    pub lists: Vec<ParagraphList>,
}

#[derive(Debug)]
pub(crate) enum Piece<'t> {
    Markup(Source),
    Text(Cow<'t, str>),
}

/// Text inside the markup of other text, such as that of a text box.
#[derive(Debug)]
pub(crate) struct Nested<'t> {
    /// The number that the markup refers to.
    pub number: u32,
    pub content: NestedContent<'t>,
}

#[derive(Debug)]
pub(crate) enum NestedContent<'t> {
    Block(Block<'t>),
    Attribute {
        text: Cow<'t, str>,
        /// Whether it is a name, not text that is seen.
        is_name: bool,
        /// The place of its value in the XML.
        span: Range<usize>,
    },
}

impl<'t> Run<'t> {
    pub fn has_visible_text(&self) -> bool {
        !self.is_hidden && self.has_text()
    }

    pub fn has_text(&self) -> bool {
        self.body
            .iter()
            .any(|piece| matches!(piece, Piece::Text(_)))
    }

    /// Whether `next` looks the same, so that the text can be translated as one.
    pub fn goes_with(&self, next: &Self) -> bool {
        let is_apart = |run: &Self| run.is_hidden || run.has_nested || run.has_field;
        if is_apart(self) || is_apart(next) || !self.fonts.agree_with(&next.fonts) {
            return false;
        }
        let same_inherited = Rc::ptr_eq(&self.inherited, &next.inherited);
        if same_inherited && self.direct == next.direct {
            return true;
        }
        let properties = self.effective();
        let others = next.effective();
        properties.len() == others.len()
            && properties.iter().all(|property| {
                let other = others.iter().find(|other| other.name == property.name);
                other == Some(property)
            })
    }

    /// The whole formatting, without the style and the fonts.
    fn effective(&self) -> Vec<Property> {
        let mut effective = self.inherited.to_vec();
        properties::combine(&mut effective, self.direct.clone());
        effective.retain(|property| !matches!(property.value, Value::Style(_) | Value::Fonts(_)));
        effective
    }

    /// Makes a merge leave out the run.
    pub fn forget_sources(&mut self) {
        self.whole = Source::default();
        for piece in &mut self.body {
            if let Piece::Markup(source) = piece {
                *source = Source::default();
            }
        }
    }

    /// Adds a run that goes with this one, except for what the merged run inherits.
    pub fn append(&mut self, next: Self) {
        let mine = properties::fonts(&self.direct);
        let others = properties::fonts(&next.direct);
        let takes_next = match (mine, others) {
            (None, None) => next.direct.len() < self.direct.len(),
            (mine, _) => mine.is_none(),
        };
        if takes_next {
            self.direct = next.direct;
        }
        let fonts = self.fonts.merge(&next.fonts);
        if let Some(origin) = self.origin.as_mut().filter(|_| fonts != self.fonts) {
            origin.fonts = Some(fonts);
        }
        self.fonts = fonts;
        if let Some((name, _)) = mine.or(others) {
            match self.fonts.is_empty() {
                true => properties::remove(&mut self.direct, name),
                false => {
                    let fonts = Property::new(name, Value::Fonts(self.fonts));
                    properties::set(&mut self.direct, fonts);
                }
            }
        }
        self.style = self.style.or(next.style);

        let mut body = next.body.into_iter();
        match (self.body.last_mut(), body.next()) {
            (Some(Piece::Markup(source)), Some(Piece::Markup(more))) => source.append(more),
            (Some(Piece::Text(text)), Some(Piece::Text(more))) => text.to_mut().push_str(&more),
            (_, piece) => self.body.extend(piece),
        }
        self.body.extend(body);
        self.whole.append(next.whole);
        self.after.append(next.before);
        self.after.append(next.after);
    }
}

impl<'t> Block<'t> {
    pub fn has_visible_text(&self) -> bool {
        let is_visible = |chunk: &Chunk<'_>| match chunk {
            Chunk::Run(run) => run.has_visible_text(),
            _ => false,
        };
        self.chunks.iter().any(|chunk| match chunk {
            Chunk::Container(container) => container.chunks.iter().any(is_visible),
            chunk => is_visible(chunk),
        })
    }

    /// Adds what is in a paragraph whose end is deleted to the start of this one.
    pub fn join(&mut self, before: Self, tokens: &Tokens<'_>) {
        if before.chunks.len() <= 2 {
            return;
        }
        // There can be many paragraphs before this one, so their chunks stay in place. Both
        // paragraphs start and end with a piece of markup.
        let mut mine = std::mem::replace(&mut self.chunks, before.chunks).into_iter();
        let Some(Chunk::Markup(mut end)) = self.chunks.pop() else {
            return;
        };
        let (mut start, mut own) = (Source::default(), Source::default());
        if let Some(Chunk::Markup(source)) = mine.next() {
            own = source;
        }
        // What is before the text of this one comes after the text of the other.
        let mut between = own.split_after(self.head - 1);
        if let Some(Chunk::Markup(first)) = self.chunks.first_mut() {
            start = std::mem::replace(first, own);
        }
        let leading = start.split_after(before.head - 1);
        if !leading.is_empty() {
            self.chunks.insert(1, Chunk::Markup(leading));
        }
        let mut mine = mine.peekable();
        match mine.peek_mut() {
            // Part of a code.
            Some(Chunk::Markup(next)) => {
                let last = end.split_last(tokens);
                let mut content = std::mem::replace(&mut end, last);
                content.append(between);
                content.append(std::mem::take(next));
                *next = content;
            }
            // No code says where this is, so it goes before the text.
            _ => {
                self.is_displaced = end.is_visible(tokens) || between.is_visible(tokens);
                if let Some(Chunk::Markup(first)) = self.chunks.first_mut() {
                    first.append(std::mem::take(&mut between));
                }
            }
        }
        self.chunks.extend(mine);
        self.is_displaced |= before.is_displaced;
        self.is_scattered |= before.is_scattered;
        self.emptied = before.emptied;
        self.emptied.append(start);
        self.emptied.append(end);
        if !self.emptied.is_empty() {
            self.emptied.add(before.region.end..self.region.start);
        }
        self.region.start = before.region.start;
        // What is missing from this one is in the one before it.
        self.missing = before.missing;
    }

    /// What lies between the start and the end of the paragraph, if there is anything.
    pub fn content(&self) -> &[Chunk<'t>] {
        match self.chunks.as_slice() {
            [_, content @ .., _] => content,
            _ => &[],
        }
    }

    /// Takes the properties that all text has from it. Okapi writes them to the paragraph,
    /// which leaves fewer inline codes.
    pub fn optimise(&mut self) {
        if self.optimisation == Optimisation::None {
            return;
        }
        let [_, content @ .., _] = self.chunks.as_mut_slice() else {
            return;
        };
        if self.optimisation == Optimisation::WithoutStyles && any_has_style(content) {
            return;
        }
        let Some(common) = common_properties(content).filter(|common| !common.is_empty()) else {
            return;
        };
        remove_properties(content, &common);
    }
}

fn any_has_style(chunks: &[Chunk<'_>]) -> bool {
    chunks.iter().any(|chunk| match chunk {
        Chunk::Markup(_) => false,
        Chunk::Run(run) => {
            let mut properties = run.direct.iter();
            properties.any(|property| property.name.1 == Symbol::STYLE)
        }
        Chunk::Container(container) => any_has_style(&container.chunks),
    })
}

/// The properties that all runs have, or nothing if there are none.
fn common_properties(chunks: &[Chunk<'_>]) -> Option<Vec<Property>> {
    let mut common: Option<Vec<Property>> = None;
    for chunk in chunks {
        let of_container;
        let properties = match chunk {
            Chunk::Markup(_) => continue,
            Chunk::Run(run) => run.direct.as_slice(),
            Chunk::Container(container) => {
                of_container = common_properties(&container.chunks).unwrap_or_default();
                &of_container
            }
        };
        if properties.is_empty() {
            return None;
        }
        match &mut common {
            Some(common) => common.retain(|property| properties.contains(property)),
            None => common = Some(properties.to_vec()),
        }
    }
    common
}

fn remove_properties(chunks: &mut [Chunk<'_>], common: &[Property]) {
    for chunk in chunks {
        match chunk {
            Chunk::Markup(_) => {}
            Chunk::Run(run) => {
                for property in common {
                    properties::remove(&mut run.direct, property.name);
                }
            }
            Chunk::Container(container) => remove_properties(&mut container.chunks, common),
        }
    }
}
