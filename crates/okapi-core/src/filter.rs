use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use crate::{
    Group, Output, PatternError, Place, Property, Section, Site, Subdocument, TextFragment,
    TextUnit,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    StartGroup(Group<'a>),
    EndGroup,
    TextUnit(TextUnit<'a>),
    Property(Property),
    /// A part without text or name. Okapi counts these when it names the units of a
    /// document inside another, so only filters that can read those send them.
    DocumentPart,
    /// The events up to the end belong to a document that [`Embedding::filter`] read.
    /// A filter that sends this has to have a [`Filter::embedding`].
    StartSubdocument(Subdocument<'a>),
    EndSubdocument,
}

impl Event<'_> {
    pub fn into_owned(self) -> Event<'static> {
        match self {
            Self::StartGroup(group) => Event::StartGroup(group.into_owned()),
            Self::EndGroup => Event::EndGroup,
            Self::TextUnit(unit) => Event::TextUnit(unit.into_owned()),
            Self::Property(property) => Event::Property(property),
            Self::DocumentPart => Event::DocumentPart,
            Self::StartSubdocument(document) => Event::StartSubdocument(Subdocument {
                name: document.name.into_owned().into(),
                content: document.content.into_owned().into(),
                ..document
            }),
            Self::EndSubdocument => Event::EndSubdocument,
        }
    }
}

/// Whether a merge can write a document, see [`Filter::checker`].
pub type Checker<'d> = Box<dyn Fn(&str) -> bool + 'd>;

/// Writes the character at an offset in another way, see [`Filter::escaper`].
pub type Escaper<'d> = Box<dyn FnMut(usize, char) -> String + 'd>;

/// Reads one document format.
pub trait Filter {
    /// Okapi's configuration identifier, for example `okf_json`.
    fn id(&self) -> &'static str;

    fn mime_type(&self) -> &'static str;

    /// The encoding the document itself names, if the format has a way to do that.
    fn declared_encoding(&self, _document: &[u8]) -> Option<String> {
        None
    }

    /// Sends the events of `input` to `sink` in document order, except that whatever
    /// lies inside the span of a text unit is sent before that unit.
    ///
    /// Events may already have been sent when an error is returned.
    fn extract<'a>(
        &self,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError>;

    /// Like [`Filter::extract`] for a document inside another: the identifiers name the
    /// section, and the parts without text are sent as well.
    fn extract_section<'a>(
        &self,
        _section: Section,
        _input: &'a str,
        _sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        Err(FilterError::Unsupported(format!(
            "{} as a subfilter",
            self.id()
        )))
    }

    /// How this filter handles documents inside its own, if it does.
    fn embedding(&self) -> Option<&dyn Embedding> {
        None
    }

    /// Appends `target` to `output`, encoded to replace `unit.span` of `input`.
    fn encode(
        &self,
        input: &str,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
        output: &mut Output<'_>,
    );

    /// Says which characters a document can have, if not all. A merge leaves out the others.
    fn characters(&self) -> Option<fn(char) -> bool> {
        None
    }

    /// Returns a function that says whether a merge can make a document of `original`, if some
    /// changes could break it. Translations that would are left out.
    fn checker<'d>(&self, _original: &'d str) -> Option<Checker<'d>> {
        None
    }

    /// Returns a function that writes a character of `document` which the document's
    /// encoding does not have. It is called for each one in order.
    fn escaper<'d>(&self, document: &'d str) -> Escaper<'d>;
}

/// What a filter does with the documents inside its own.
pub trait Embedding {
    /// The filter that reads those in such a place.
    fn filter(&self, place: Place) -> &dyn Filter;

    /// Returns what to replace in `input` to make `edits` in the document at `site`, whose
    /// [`Subdocument::content`] is `content`. The edits are for `content`, and the result
    /// is for `input`. Both are in order, without overlaps, and begin and end between
    /// characters. The second result is where `content` has edits that `input` cannot have.
    ///
    /// There is one replacement for each of the other edits, in the same order, or a single
    /// one for the whole site.
    fn replace(
        &self,
        input: &str,
        site: &Site,
        content: &str,
        edits: &[Replacement],
    ) -> (Vec<Replacement>, Vec<Range<usize>>);
}

/// A change in a document that is inside another or around it, see [`Embedding::replace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub span: Range<usize>,
    pub content: Vec<ReplacementPart>,
}

impl Replacement {
    /// What it writes, without any changes in the parts of `document` that it copies.
    pub fn text(&self, document: &str) -> String {
        let parts = self.content.iter().map(|part| match part {
            ReplacementPart::Text(text) => text,
            ReplacementPart::Copy(span) => &document[span.clone()],
        });
        parts.collect()
    }
}

/// A part of what a [`Replacement`] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplacementPart {
    Text(String),
    /// A part of the original, with the changes in it. It has to be inside the replaced
    /// span.
    Copy(Range<usize>),
}

/// Sends the events of a document inside another, between those for its start and its end.
///
/// Units and groups without a name get one from that of the document and a number. Okapi
/// counts the parts without a name for this, too.
pub fn extract_subdocument<'a>(
    filter: &dyn Filter,
    document: Subdocument<'a>,
    sink: &mut dyn FnMut(Event<'a>),
) -> Result<(), FilterError> {
    let Subdocument {
        section,
        name,
        content,
        ..
    } = document.clone();
    sink(Event::StartSubdocument(document));
    let mut unnamed = 0;
    let mut each = |mut event: Event<'a>| {
        let own_name = match &mut event {
            Event::TextUnit(unit) => Some(&mut unit.name),
            Event::StartGroup(group) => Some(&mut group.name),
            Event::DocumentPart => None,
            _ => return sink(event),
        };
        match own_name {
            Some(Some(own_name)) if !own_name.is_empty() => {}
            own_name => {
                unnamed += 1;
                if let Some(own_name) = own_name {
                    *own_name = Some(format!("{name}_{unnamed}").into());
                }
            }
        }
        sink(event);
    };
    let result = match &content {
        Cow::Borrowed(content) => filter.extract_section(section, content, &mut each),
        Cow::Owned(content) => {
            filter.extract_section(section, content, &mut |event| each(event.into_owned()))
        }
    };
    sink(Event::EndSubdocument);
    result
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterError {
    /// The document is malformed. Line and column are 1-based, the column in characters.
    Syntax {
        line: usize,
        column: usize,
        message: String,
    },
    Pattern(PatternError),
    /// The configuration asks for something this filter does not do.
    Unsupported(String),
    /// The document would become huge, for example because the translation repeats codes often.
    TooLarge,
}

impl FilterError {
    pub fn syntax_at(input: &str, offset: usize, message: impl Into<String>) -> Self {
        let before = &input[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        Self::Syntax {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
            message: message.into(),
        }
    }
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax {
                line,
                column,
                message,
            } => write!(f, "line {line}, column {column}: {message}"),
            Self::Pattern(error) => error.fmt(f),
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            Self::TooLarge => {
                f.write_str("the document would have too much text or too many inline codes")
            }
        }
    }
}

impl std::error::Error for FilterError {}

impl From<PatternError> for FilterError {
    fn from(error: PatternError) -> Self {
        Self::Pattern(error)
    }
}
