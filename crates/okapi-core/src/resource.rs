use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

/// An identifier such as `tu12` or `sg3`, kept unformatted until it is written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResourceId(Identifier);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Identifier {
    Numbered {
        section: Option<Section>,
        prefix: &'static str,
        number: u32,
    },
    Named(Arc<str>),
}

/// Where a document lies inside another. The identifiers in it, such as `sg1_sf2_tu3`,
/// begin with this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Section {
    parent: SectionParent,
    number: u32,
}

/// What a [`Section`] belongs to in the outer document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SectionParent {
    Document,
    /// The group with this number.
    Group(u32),
    /// The text unit with this number.
    TextUnit(u32),
}

impl Section {
    /// `number` counts the sections of the whole outer document.
    pub const fn new(parent: SectionParent, number: u32) -> Self {
        Self { parent, number }
    }

    fn write_parent(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.parent {
            SectionParent::Document => f.write_str("sd1"),
            SectionParent::Group(group) => write!(f, "sg{group}"),
            SectionParent::TextUnit(unit) => write!(f, "tu{unit}"),
        }
    }
}

impl ResourceId {
    pub const fn text_unit(number: u32) -> Self {
        Self::new("tu", number)
    }

    pub const fn group(number: u32) -> Self {
        Self::new("sg", number)
    }

    /// A part of the document that is not text.
    pub const fn document_part(number: u32) -> Self {
        Self::new("dp", number)
    }

    /// An identifier that follows other rules.
    pub fn named(name: impl Into<Arc<str>>) -> Self {
        Self(Identifier::Named(name.into()))
    }

    const fn new(prefix: &'static str, number: u32) -> Self {
        Self(Identifier::Numbered {
            section: None,
            prefix,
            number,
        })
    }

    /// The same identifier in a document that is a section of another. One with a name
    /// stays as it is.
    pub fn within(mut self, inside: Option<Section>) -> Self {
        if let Identifier::Numbered { section, .. } = &mut self.0 {
            *section = inside;
        }
        self
    }
}

impl fmt::Display for ResourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Identifier::Numbered {
                section,
                prefix,
                number,
            } => {
                if let Some(section) = section {
                    section.write_parent(f)?;
                    write!(f, "_sf{}_", section.number)?;
                }
                write!(f, "{prefix}{number}")
            }
            Identifier::Named(name) => f.write_str(name),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeKind {
    Open,
    Close,
    /// A code without a partner, such as a variable or a line break.
    Placeholder,
}

/// An inline code: something inside the text that must not be translated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Code<'a> {
    /// Byte offset in [`TextFragment::text`] at which the code sits.
    pub offset: usize,
    pub id: u32,
    pub kind: CodeKind,
    /// Whether an opening or closing code has its partner in the same text.
    pub paired: bool,
    /// Okapi's code type, for example `regxph` for codes found by a rule.
    pub code_type: Cow<'a, str>,
    /// What the translator sees. Without a `span` it is also what a merge writes.
    pub data: Cow<'a, str>,
    /// Where the code sits in the input, if a merge should copy it from there.
    /// Other units, such as translatable attributes, may lie inside.
    pub span: Option<Range<usize>>,
}

impl<'a> Code<'a> {
    /// The same code, without a copy of its texts.
    pub(crate) fn borrowed(&self) -> Code<'_> {
        Code {
            code_type: Cow::Borrowed(&self.code_type),
            data: Cow::Borrowed(&self.data),
            span: self.span.clone(),
            ..*self
        }
    }

    /// A code without a partner that a merge writes as `data`.
    pub fn placeholder(
        offset: usize,
        code_type: impl Into<Cow<'a, str>>,
        data: impl Into<Cow<'a, str>>,
    ) -> Self {
        Self {
            offset,
            id: 0,
            kind: CodeKind::Placeholder,
            paired: false,
            code_type: code_type.into(),
            data: data.into(),
            span: None,
        }
    }

    pub fn into_owned(self) -> Code<'static> {
        Code {
            code_type: owned(self.code_type),
            data: owned(self.data),
            ..self
        }
    }
}

fn owned(text: Cow<'_, str>) -> Cow<'static, str> {
    Cow::Owned(text.into_owned())
}

/// Text with inline codes.
///
/// Codes live beside the text rather than in it, so text without codes stays a
/// plain borrowed slice. `codes` is ordered by offset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TextFragment<'a> {
    pub text: Cow<'a, str>,
    pub codes: Vec<Code<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part<'f, 'a> {
    Text(&'f str),
    Code(&'f Code<'a>),
}

impl<'a> TextFragment<'a> {
    pub fn plain(text: impl Into<Cow<'a, str>>) -> Self {
        Self {
            text: text.into(),
            codes: Vec::new(),
        }
    }

    pub fn into_owned(self) -> TextFragment<'static> {
        TextFragment {
            text: owned(self.text),
            codes: self.codes.into_iter().map(Code::into_owned).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.codes.is_empty()
    }

    /// The text runs and codes in reading order. Empty runs are left out.
    pub fn parts(&self) -> impl Iterator<Item = Part<'_, 'a>> {
        let mut position = 0;
        let mut codes = self.codes.iter().peekable();
        std::iter::from_fn(move || {
            let run_end = codes.peek().map_or(self.text.len(), |code| code.offset);
            if position < run_end {
                let run = &self.text[position..run_end];
                position = run_end;
                return Some(Part::Text(run));
            }
            codes.next().map(Part::Code)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub from: Option<String>,
    /// Whether it says that it is about the source. Otherwise it says nothing on that.
    pub annotates_source: bool,
    pub text: String,
}

/// Information for the translator. Units of one object share it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitMeta {
    pub notes: Vec<Note>,
    pub context: Vec<(String, String)>,
    pub min_width: Option<String>,
    pub max_width: Option<String>,
    pub min_height: Option<String>,
    pub max_height: Option<String>,
    /// The unit of the sizes, such as `pixel` or `char`.
    pub size_unit: Option<String>,
}

/// Information for the translator about all units in a group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupMeta {
    pub context: Option<ContextGroup>,
    pub notes: Vec<String>,
}

/// Context with a name, as types with their values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextGroup {
    pub name: String,
    pub context: Vec<(String, String)>,
}

/// The surroundings of a text unit, which decide how it has to be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Ordinary text of the document.
    Content,
    /// Between quotes. The byte before the unit is the quote.
    Quoted,
    /// A value written without the quotes it could have.
    Unquoted,
    /// A section without any escapes.
    Verbatim,
}

/// Where a translation can have the codes of a unit. If one has them elsewhere, a merge
/// writes all of them after the text, as they are in the source, except for the first of
/// [`TextUnit::outer_codes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeOrder {
    /// Anywhere.
    #[default]
    Free,
    /// Where elements still contain each other. A tag whose partner is not in the text can
    /// neither go nor pass another one.
    Nested,
    /// Only where the source has them, for a reason that they do not show. An example is an
    /// element that begins in the text and ends in one of the [`TextUnit::foreign`] parts.
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextUnit<'a> {
    pub id: ResourceId,
    pub name: Option<Cow<'a, str>>,
    /// What the unit is in its document, such as `paragraph` (XLIFF's `restype`).
    pub unit_type: Option<Cow<'a, str>>,
    pub source: TextFragment<'a>,
    /// The translation that the document has already.
    pub target: Option<TextFragment<'a>>,
    /// Where the encoded source text sits in the input.
    pub span: Range<usize>,
    /// Parts of `span`, in order, that belong neither to the text nor to a code.
    /// When the text is replaced, each stays between the same codes, after the text there. If
    /// the translation has other codes, all follow it.
    pub foreign: Vec<Range<usize>>,
    pub code_order: CodeOrder,
    /// How many codes at the start and at the end of the source are not inside the root
    /// element of the document, which can itself be a code. There is only whitespace around
    /// them, and a translation has to have them in the same places.
    pub outer_codes: (usize, usize),
    pub place: Place,
    /// Whether whitespace is part of the text rather than of the layout.
    pub preserve_whitespace: bool,
    pub meta: Option<Arc<UnitMeta>>,
}

impl<'a> TextUnit<'a> {
    /// A unit of plain content with significant whitespace.
    pub fn new(id: ResourceId, source: TextFragment<'a>, span: Range<usize>) -> Self {
        Self {
            id,
            name: None,
            unit_type: None,
            source,
            target: None,
            span,
            foreign: Vec::new(),
            code_order: CodeOrder::Free,
            outer_codes: (0, 0),
            place: Place::Content,
            preserve_whitespace: true,
            meta: None,
        }
    }

    pub fn into_owned(self) -> TextUnit<'static> {
        TextUnit {
            name: self.name.map(owned),
            unit_type: self.unit_type.map(owned),
            source: self.source.into_owned(),
            target: self.target.map(TextFragment::into_owned),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<'a> {
    pub id: ResourceId,
    pub name: Option<Cow<'a, str>>,
    pub meta: Option<Box<GroupMeta>>,
}

impl Group<'_> {
    pub fn into_owned(self) -> Group<'static> {
        Group {
            name: self.name.map(owned),
            ..self
        }
    }
}

/// A document inside another, such as HTML in a JSON string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subdocument<'a> {
    pub section: Section,
    pub name: Cow<'a, str>,
    pub site: Site,
    /// Its content without the escapes of the outer document. The spans of its units
    /// are places in here.
    pub content: Cow<'a, str>,
}

/// Where a [`Subdocument`] sits in the outer document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub place: Place,
    pub span: Range<usize>,
    /// Parts of `span` that do not belong to it, in order.
    pub foreign: Vec<Foreign>,
    /// Whether an element begins in the document and ends in one of these parts, or the other
    /// way round.
    pub is_tied: bool,
}

impl Site {
    pub const fn new(place: Place, span: Range<usize>) -> Self {
        Self {
            place,
            span,
            foreign: Vec::new(),
            is_tied: false,
        }
    }
}

/// A part of the outer document in the middle of a [`Subdocument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreign {
    pub span: Range<usize>,
    /// What stands for it in [`Subdocument::content`]. Can be empty.
    pub marker: String,
}

impl Subdocument<'_> {
    /// The identifier of the group that stands for it.
    pub const fn id(&self) -> SubdocumentId {
        SubdocumentId(self.section)
    }
}

/// An identifier such as `sg1_ssf2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubdocumentId(Section);

impl fmt::Display for SubdocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_parent(f)?;
        write!(f, "_ssf{}", self.0.number)
    }
}

/// Something that is not text but depends on the language of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub kind: PropertyKind,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    /// The span is a language tag.
    Language,
    /// The span is the ` dir="..."` attribute of the document element, or the empty
    /// place for one.
    Direction,
}
