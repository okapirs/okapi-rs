//! Builds text units, groups and inline codes from what the extractor finds, and
//! numbers them.
//!
//! Okapi also numbers the parts of a document that are not text. Some inline codes
//! show such a number, so they are counted here as well.

use std::borrow::Cow;
use std::ops::Range;

use okapi_core::{
    Code, CodeFinder, CodeKind, CodeOrder, Event, Filter, FilterError, Foreign, Group, Place,
    Property, PropertyKind, ResourceId, Section, SectionParent, Site, Subdocument, TextUnit,
    extract_subdocument,
};

use crate::text::{Draft, PROTECTED_TYPE, Tags};

pub struct Builder<'f, 'a> {
    input: &'a str,
    /// Set if the document is inside another.
    section: Option<Section>,
    sink: &'f mut dyn FnMut(Event<'a>),
    code_finder: Option<&'f CodeFinder>,
    units: u32,
    parts: u32,
    groups: u32,
    /// Documents inside this one.
    sections: u32,
    open: Vec<Open<'a>>,
    /// Where in `open` the outermost unit with a name is.
    named: Option<usize>,
    /// A code that is still growing: an inline element that is not to be translated.
    protected: Option<Protected<'a>>,
    /// Whether whatever is not text joins the current document part.
    in_part: bool,
    /// Whether that document part has a name.
    part_is_named: bool,
    /// The end of the tag or text that is being processed.
    pub position: usize,
    /// Kept only if no element can lack a tag.
    pub tags: Option<Tags<'a>>,
    /// Drafts to use again.
    spare: Vec<Draft<'a>>,
}

enum Open<'a> {
    Unit(OpenUnit<'a>),
    Group {
        number: u32,
        name: Option<Cow<'a, str>>,
        /// Inside a unit, the group is one of the unit's codes.
        code: Option<usize>,
    },
}

struct OpenUnit<'a> {
    number: u32,
    name: Option<Cow<'a, str>>,
    unit_type: Option<Cow<'a, str>>,
    preserve_whitespace: bool,
    place: Place,
    /// Whether the unit began with a tag.
    has_tag: bool,
    /// Units inside this one.
    nested: u32,
    /// Where the content begins.
    start: usize,
    draft: Draft<'a>,
}

impl OpenUnit<'_> {
    /// Whether something other than text belongs to the unit.
    fn has_skeleton(&self) -> bool {
        self.has_tag || self.nested > 0
    }
}

struct Protected<'a> {
    data: Cow<'a, str>,
    span: Range<usize>,
}

/// The text of a unit that turned out to be a document of its own.
pub struct UnitText<'a> {
    pub parent: SectionParent,
    /// The name of the unit, or else its type.
    pub name: Option<Cow<'a, str>>,
    pub site: Site,
}

/// An attribute that is a text unit of its own.
pub struct AttributeUnit<'a> {
    pub unit_type: Cow<'a, str>,
    pub value: Range<usize>,
    pub quoted: bool,
    pub preserve_whitespace: bool,
}

impl<'f, 'a> Builder<'f, 'a> {
    pub fn new(
        input: &'a str,
        section: Option<Section>,
        code_finder: Option<&'f CodeFinder>,
        sink: &'f mut dyn FnMut(Event<'a>),
    ) -> Self {
        Self {
            input,
            section,
            sink,
            code_finder,
            units: 0,
            parts: 0,
            groups: 0,
            sections: 0,
            open: Vec::new(),
            named: None,
            protected: None,
            in_part: false,
            part_is_named: false,
            position: 0,
            tags: None,
            spare: Vec::new(),
        }
    }

    pub fn in_unit(&self) -> bool {
        matches!(self.open.last(), Some(Open::Unit(_)))
    }

    pub fn in_group(&self) -> bool {
        matches!(self.open.last(), Some(Open::Group { .. }))
    }

    /// The innermost open unit, even if there is a group inside.
    fn unit(&mut self) -> Option<&mut OpenUnit<'a>> {
        self.open.iter_mut().rev().find_map(|open| match open {
            Open::Unit(unit) => Some(unit),
            Open::Group { .. } => None,
        })
    }

    pub fn has_content(&mut self, whitespace_counts: bool) -> bool {
        let input = self.input;
        self.unit()
            .is_some_and(|unit| unit.draft.has_content(input, whitespace_counts))
    }

    // Text units

    /// Starts a unit. `has_tag` says that it begins with the current tag, and
    /// `start` is where its content begins.
    pub fn start_unit(&mut self, has_tag: bool, start: usize, preserve_whitespace: bool) {
        self.end_part();
        self.units += 1;
        let number = self.units;
        match self.open.last_mut() {
            Some(Open::Unit(parent)) if parent.draft.is_empty() => self.discard_unit(),
            Some(Open::Unit(parent)) => parent.nested += 1,
            _ => {}
        }
        self.open.push(Open::Unit(OpenUnit {
            number,
            name: None,
            unit_type: None,
            preserve_whitespace,
            place: Place::Content,
            has_tag,
            nested: 0,
            start,
            draft: self.spare.pop().unwrap_or_default(),
        }));
    }

    /// Names the innermost unit. Without a name of its own it gets that of the
    /// outermost open unit with one.
    pub fn name_unit(&mut self, name: Option<Cow<'a, str>>) {
        // The unit that had the name may have ended, and another one be in its place.
        let inherited = self.named.and_then(|named| match self.open.get(named)? {
            Open::Unit(unit) => unit.name.clone(),
            Open::Group { .. } => None,
        });
        let named = self.named.filter(|_| inherited.is_some());
        let name = name.or(inherited);
        let is_unit = |open: &Open<'_>| matches!(open, Open::Unit(_));
        let Some(innermost) = self.open.iter().rposition(is_unit) else {
            return;
        };
        self.named = named.or(name.is_some().then_some(innermost));
        if let Open::Unit(unit) = &mut self.open[innermost] {
            unit.name = name;
        }
    }

    pub fn set_unit_type(&mut self, unit_type: Cow<'a, str>) {
        if let Some(unit) = self.unit() {
            unit.unit_type = Some(unit_type);
        }
    }

    pub fn set_place(&mut self, place: Place) {
        if let Some(unit) = self.unit() {
            unit.place = place;
        }
    }

    pub fn set_preserve_whitespace(&mut self, preserve: bool) {
        if let Some(Open::Unit(unit)) = self.open.last_mut() {
            unit.preserve_whitespace = preserve;
        }
    }

    /// Drops a unit without content. What it began with becomes a document part.
    pub fn discard_unit(&mut self) {
        let Some(Open::Unit(mut unit)) = self.open.pop() else {
            return;
        };
        unit.draft.clear();
        self.spare.push(unit.draft);
        // Okapi takes the last thing that is not text for the place of the text.
        if unit.has_tag || unit.nested > 1 {
            self.add_to_part();
            self.end_part();
        }
    }

    fn next_unit(&mut self) -> ResourceId {
        self.units += 1;
        ResourceId::text_unit(self.units).within(self.section)
    }

    pub fn end_unit(&mut self) {
        let Some(Open::Unit(mut unit)) = self.open.pop() else {
            return;
        };
        let tags = self.tags.as_ref();
        let ties = tags.map(|tags| unit.draft.ties(tags));
        let text = unit
            .draft
            .finish(self.input, unit.preserve_whitespace, self.code_finder);
        self.spare.push(unit.draft);
        let codes = &text.source.codes;
        let is_alone = |code: &Code<'_>| code.kind != CodeKind::Placeholder && !code.paired;
        let code_order = match ties {
            Some(ties) if ties.bind(codes) => CodeOrder::Fixed,
            Some(_) => CodeOrder::Nested,
            None if !text.foreign.is_empty() && codes.iter().any(is_alone) => CodeOrder::Fixed,
            None => CodeOrder::Free,
        };
        let outer_codes = tags.map_or((0, 0), |tags| tags.outer_codes(&text.source));
        (self.sink)(Event::TextUnit(TextUnit {
            id: ResourceId::text_unit(unit.number).within(self.section),
            name: unit.name,
            unit_type: unit.unit_type,
            source: text.source,
            target: None,
            span: text.span.unwrap_or(unit.start..unit.start),
            foreign: text.foreign,
            code_order,
            outer_codes,
            place: unit.place,
            preserve_whitespace: unit.preserve_whitespace,
            meta: None,
        }));
    }

    pub fn attribute_unit(&mut self, attribute: AttributeUnit<'a>) -> ResourceId {
        let id = self.next_unit();
        let mut draft = self.spare.pop().unwrap_or_default();
        draft.push_encoded(self.input, attribute.value.clone(), true);
        let text = draft.finish(self.input, attribute.preserve_whitespace, self.code_finder);
        self.spare.push(draft);
        (self.sink)(Event::TextUnit(TextUnit {
            id: id.clone(),
            name: None,
            unit_type: Some(attribute.unit_type),
            source: text.source,
            target: None,
            span: attribute.value,
            foreign: Vec::new(),
            code_order: match self.tags {
                Some(_) => CodeOrder::Nested,
                None => CodeOrder::Free,
            },
            outer_codes: (0, 0),
            place: match attribute.quoted {
                true => Place::Quoted,
                false => Place::Unquoted,
            },
            preserve_whitespace: attribute.preserve_whitespace,
            meta: None,
        }));
        id
    }

    pub fn property(&mut self, kind: PropertyKind, span: Range<usize>) {
        (self.sink)(Event::Property(Property { kind, span }));
    }

    pub fn text(&mut self, span: Range<usize>) {
        if let Some(unit) = self.unit() {
            unit.draft.push_text(span);
        }
    }

    pub fn reference(&mut self, span: Range<usize>, character: Option<char>) {
        if let Some(unit) = self.unit() {
            unit.draft.push_reference(span, character);
        }
    }

    // Codes

    pub fn code(
        &mut self,
        kind: CodeKind,
        code_type: Cow<'a, str>,
        data: Cow<'a, str>,
        span: Range<usize>,
    ) {
        if let Some(unit) = self.unit() {
            unit.draft.push_code(Code {
                kind,
                span: Some(span),
                ..Code::placeholder(0, code_type, data)
            });
        }
    }

    /// Notes what stands for an attribute of the unit's next code, if a subfilter reads
    /// the unit.
    pub fn mark(&mut self, span: Range<usize>, marker: String) {
        if let Some(unit) = self.unit() {
            unit.draft.mark(Foreign { span, marker });
        }
    }

    /// Adds to the code for an inline element that is not to be translated.
    pub fn protect(&mut self, span: Range<usize>, shown: Cow<'a, str>) {
        let Some(protected) = &mut self.protected else {
            self.protected = Some(Protected { data: shown, span });
            return;
        };
        let whole = protected.span.start..span.end;
        let as_written = |data: &Cow<'_, str>| matches!(data, Cow::Borrowed(_));
        let input = self.input;
        protected.data = match (&mut protected.data, shown) {
            (data, shown)
                if as_written(data) && as_written(&shown) && protected.span.end == span.start =>
            {
                Cow::Borrowed(&input[whole.clone()])
            }
            (data, shown) => Cow::Owned(std::mem::take(data).into_owned() + &shown),
        };
        protected.span = whole;
    }

    /// Takes a part out of the element that is not to be translated, because it has
    /// codes of its own. Returns where the first of them has to begin so that it covers
    /// what came before. The rest is left for the code of the element, which shows all.
    pub fn split_protected(&mut self, part: Range<usize>) -> usize {
        let Some(protected) = &mut self.protected else {
            return part.start;
        };
        let start = protected.span.start;
        protected.span = part.end..part.end;
        protected.data = Cow::Owned(std::mem::take(&mut protected.data).into_owned());
        start
    }

    pub fn end_protected(&mut self) {
        if let Some(Protected { data, span }) = self.protected.take() {
            self.code(
                CodeKind::Placeholder,
                Cow::Borrowed(PROTECTED_TYPE),
                data,
                span,
            );
        }
    }

    // Groups

    pub fn start_group(
        &mut self,
        name: Option<Cow<'a, str>>,
        code_type: Cow<'a, str>,
        id: ResourceId,
        span: Range<usize>,
    ) {
        let number = self.groups;
        let mut code = None;
        if let Some(Open::Unit(unit)) = self.open.last_mut() {
            code = Some(unit.draft.push_code(Code {
                span: Some(span),
                ..Code::placeholder(0, code_type, format!("[#${id}]"))
            }));
        }
        (self.sink)(Event::StartGroup(Group {
            id,
            name: name.clone(),
            meta: None,
        }));
        self.open.push(Open::Group { number, name, code });
    }

    pub fn next_group(&mut self) -> ResourceId {
        self.end_part();
        self.groups += 1;
        ResourceId::group(self.groups).within(self.section)
    }

    pub fn end_group(&mut self) {
        let Some(Open::Group { code, .. }) = self.open.pop() else {
            return;
        };
        // What came last becomes part of the group's end.
        self.drop_part();
        let end = self.position;
        if let (Some(code), Some(Open::Unit(unit))) = (code, self.open.last_mut()) {
            unit.draft.extend_code(code, end);
        }
        (self.sink)(Event::EndGroup);
    }

    // Documents inside this one

    /// What a document at this place belongs to, and the name of that.
    pub fn parent(&self) -> (SectionParent, Option<Cow<'a, str>>) {
        match self.open.last() {
            Some(Open::Unit(unit)) if unit.has_skeleton() => {
                (SectionParent::TextUnit(unit.number), unit.name.clone())
            }
            Some(Open::Group { number, name, .. }) => (SectionParent::Group(*number), name.clone()),
            _ => (SectionParent::Document, None),
        }
    }

    /// Drops the current unit and returns where its text is.
    pub fn take_unit(&mut self) -> Option<UnitText<'a>> {
        let Some(Open::Unit(unit)) = self.open.last_mut() else {
            return None;
        };
        let name = unit.name.take().filter(|_| unit.has_skeleton());
        let tags = self.tags.as_ref();
        let ties = tags.map(|tags| unit.draft.ties(tags));
        let is_tied = ties.is_some_and(|ties| ties.to_foreign || ties.has_half);
        let text = UnitText {
            parent: SectionParent::TextUnit(unit.number),
            name: name.or(unit.unit_type.take()),
            site: match unit.draft.span() {
                Some((span, foreign)) => Site {
                    place: unit.place,
                    span,
                    foreign,
                    is_tied,
                },
                None => Site::new(unit.place, unit.start..unit.start),
            },
        };
        self.discard_unit();
        Some(text)
    }

    pub fn subdocument(
        &mut self,
        filter: &dyn Filter,
        (parent, name): (SectionParent, Option<Cow<'a, str>>),
        site: Site,
        content: Cow<'a, str>,
    ) -> Result<(), FilterError> {
        self.sections += 1;
        let document = Subdocument {
            section: Section::new(parent, self.sections),
            // Without a name it gets the identifier of the outer document.
            name: name.unwrap_or("sd1".into()),
            site,
            content,
        };
        extract_subdocument(filter, document, self.sink)
    }

    // Document parts

    /// Starts a document part, which ends the current one or the current unit.
    pub fn start_part(&mut self, is_named: bool) {
        if self.in_part {
            self.end_part();
        } else if self.in_unit() {
            self.end_unit();
        }
        self.in_part = true;
        self.part_is_named = is_named;
        self.next_part();
    }

    pub fn end_part(&mut self) {
        if std::mem::take(&mut self.in_part) {
            self.send_part(self.part_is_named);
        }
    }

    /// Ends the current part where Okapi forgets it. It keeps its number.
    pub fn drop_part(&mut self) {
        self.in_part = false;
    }

    /// Takes the identifier of a part that belongs to an inline code.
    pub fn next_part(&mut self) -> ResourceId {
        self.parts += 1;
        ResourceId::document_part(self.parts).within(self.section)
    }

    pub fn send_part(&mut self, is_named: bool) {
        if self.section.is_some() && !is_named {
            (self.sink)(Event::DocumentPart);
        }
    }

    /// Says that there is something that is not text.
    pub fn add_to_part(&mut self) {
        if !self.in_part {
            self.start_part(false);
        }
    }

    pub fn finish(mut self) {
        // The code of a group that never ends must not reach further than what follows
        // it in the unit, or a merge would write that twice.
        let mut unit = None;
        for open in &mut self.open {
            match open {
                Open::Unit(open) => unit = Some(&mut open.draft),
                Open::Group { code, .. } => {
                    if let (Some(code), Some(draft)) = (code.take(), unit.take()) {
                        draft.extend_code_to_next(code);
                    }
                }
            }
        }
        while let Some(open) = self.open.last() {
            match open {
                Open::Unit(_) => self.end_unit(),
                Open::Group { .. } => self.end_group(),
            }
        }
    }
}
