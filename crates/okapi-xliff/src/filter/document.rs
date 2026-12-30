//! The structure of an XLIFF document: files, groups and units.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use okapi_core::same_language;
use quick_xml::events::BytesStart;

use super::config::XliffConfig;
use super::content::ContentReader;
use super::sdl::{self, TagDefinitions};
use super::text::Container;
use super::xml::{Node, Result, Xml, local_name};

const XLIFF_NAMESPACE: &str = "urn:oasis:names:tc:xliff:document:1.";
const OKAPI_NAMESPACE: &str = "okapi-framework:xliff-extensions";
const MEMOQ_NAMESPACE: &str = "MQXliff";

pub(super) enum Item<'x> {
    StartFile(File<'x>),
    EndFile,
    StartGroup(Group<'x>),
    EndGroup,
    Unit(Box<Unit<'x>>),
}

pub(super) struct File<'x> {
    pub original: Cow<'x, str>,
    pub data_type: Option<Cow<'x, str>>,
    pub target_language: Option<Cow<'x, str>>,
    /// Where the start tag is.
    pub tag: Range<usize>,
}

/// How large a translation can be.
#[derive(Default)]
pub(super) struct Sizes<'x> {
    pub width: Option<Cow<'x, str>>,
    pub height: Option<Cow<'x, str>>,
    pub unit: Option<Cow<'x, str>>,
}

pub(super) struct Group<'x> {
    pub id: Cow<'x, str>,
    pub name: Option<Cow<'x, str>>,
    pub group_type: Option<Cow<'x, str>>,
    pub sizes: Sizes<'x>,
    pub context: Option<ContextGroup<'x>>,
}

#[derive(Default)]
pub(super) struct ContextGroup<'x> {
    pub name: Option<Cow<'x, str>>,
    pub purpose: Option<Cow<'x, str>>,
    pub crc: Option<Cow<'x, str>>,
    pub contexts: Vec<Context<'x>>,
    /// The text after the last context.
    pub end: Cow<'x, str>,
}

pub(super) struct Context<'x> {
    /// The text before it, which should be whitespace.
    pub before: Cow<'x, str>,
    pub context_type: Cow<'x, str>,
    pub match_mandatory: Option<Cow<'x, str>>,
    pub crc: Option<Cow<'x, str>>,
    pub value: Cow<'x, str>,
}

/// An element with a text in the document.
pub(super) struct Element {
    /// The start tag, or the whole element if it is empty.
    pub tag: Range<usize>,
    /// The end tag. It has no length if the element is empty.
    pub end: Range<usize>,
}

pub(super) struct Unit<'x> {
    pub id: Cow<'x, str>,
    pub name: Option<Cow<'x, str>>,
    pub unit_type: Option<Cow<'x, str>>,
    pub sizes: Sizes<'x>,
    pub is_translatable: bool,
    pub is_approved: bool,
    pub preserve_whitespace: bool,
    /// The place in the image of a dialog, for example.
    pub coordinates: Option<Cow<'x, str>>,
    pub source: Container<'x>,
    pub target: Option<Target<'x>>,
    /// The alternatives for the whole unit, and those for a segment.
    pub alternatives: Vec<Alternative<'x>>,
    pub context: Option<ContextGroup<'x>>,
    /// Those about the unit come first, then those about the source and the target.
    pub notes: Vec<Note<'x>>,
    pub places: Places,
}

impl Unit<'_> {
    /// Gives the codes the ids that they have in a new document.
    pub fn balance(&mut self) {
        self.source.balance();
        if let Some(target) = &mut self.target {
            target.content.balance();
        }
    }
}

/// Where the parts of a unit are.
#[derive(Default)]
pub(super) struct Places {
    /// The `<source>` or `<seg-source>` whose text it has.
    pub source: Option<Element>,
    /// The one after which a target belongs.
    pub last_source: Option<Element>,
    /// The start tag of each `<sdl:seg>` with its id.
    pub sdl_segments: Vec<(String, Range<usize>)>,
}

pub(super) struct Target<'x> {
    pub content: Container<'x>,
    pub state: Option<Cow<'x, str>>,
    pub state_qualifier: Option<Cow<'x, str>>,
    pub coordinates: Option<Cow<'x, str>>,
    pub place: Element,
}

pub(super) struct Alternative<'x> {
    /// The segment that it is for.
    pub segment: Option<Cow<'x, str>>,
    pub score: i32,
    pub origin: Cow<'x, str>,
    /// How it matches, in Okapi's words.
    pub match_type: Option<Cow<'x, str>>,
    pub engine: Option<Cow<'x, str>>,
    pub source: Option<(Option<Cow<'x, str>>, Container<'x>)>,
    pub target: Option<(Option<Cow<'x, str>>, Container<'x>)>,
    pub context: Option<ContextGroup<'x>>,
}

pub(super) struct Note<'x> {
    pub about: Option<About>,
    pub from: Option<Cow<'x, str>>,
    pub priority: Option<i32>,
    pub text: Cow<'x, str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum About {
    General,
    Source,
    Target,
}

/// The attributes of the elements for the structure.
#[derive(Default)]
struct Attributes<'x> {
    id: Option<Cow<'x, str>>,
    name: Option<Cow<'x, str>>,
    resource_type: Option<Cow<'x, str>>,
    translate: Option<bool>,
    is_approved: bool,
    is_merged: bool,
    sizes: Sizes<'x>,
}

pub(super) struct DocumentReader<'x, 'c> {
    xml: Xml<'x>,
    config: &'c XliffConfig,
    definitions: Option<TagDefinitions<'x>>,
    /// Whether whitespace belongs to the text in each open element.
    preserve: Vec<bool>,
    /// Each open group with its depth, its id and whether its units are translatable.
    groups: Vec<(usize, Cow<'x, str>, bool)>,
    group_ids: HashSet<Cow<'x, str>>,
    group_number: u32,
    /// The ids of the units in the file, if they matter.
    unit_ids: HashSet<Cow<'x, str>>,
    /// See [`Self::with_ids`].
    keeps_ids: bool,
}

impl<'x, 'c> DocumentReader<'x, 'c> {
    pub fn new(input: &'x str, config: &'c XliffConfig) -> Self {
        Self {
            xml: Xml::new(input),
            config,
            definitions: None,
            preserve: vec![config.preserve_whitespace],
            groups: Vec::new(),
            group_ids: HashSet::new(),
            group_number: 0,
            unit_ids: HashSet::new(),
            keeps_ids: false,
        }
    }

    /// For a file whose ids say which code of another file each one is.
    pub fn with_ids(self) -> Self {
        Self {
            keeps_ids: true,
            ..self
        }
    }

    /// Reads the whole document.
    pub fn read(mut self, mut sink: impl FnMut(Item<'x>) -> Result<()>) -> Result<()> {
        self.root()?;
        // The files that have begun, each with its depth and whether its body has. One can be in
        // the body of another.
        let mut files: Vec<(usize, Option<File<'x>>)> = Vec::new();
        loop {
            let node = self.next()?;
            let depth = self.xml.depth;
            let tag = match node {
                Node::Start(tag) => tag,
                Node::End => {
                    if self.groups.pop_if(|(at, ..)| *at == depth).is_some() {
                        sink(Item::EndGroup)?;
                    }
                    if let Some((_, None)) = files.pop_if(|(at, _)| *at == depth) {
                        sink(Item::EndFile)?;
                    }
                    continue;
                }
                Node::Text(_) => continue,
                Node::Eof => return Ok(()),
            };
            match (local_name(&tag), files.last_mut()) {
                (b"file", None | Some((_, None))) => {
                    self.unit_ids.clear();
                    files.push((depth - 1, Some(self.file(&tag)?)));
                }
                (name, Some((at, waiting @ Some(_)))) => {
                    let is_child = depth == *at + 2;
                    if is_child && name == b"body" {
                        if let Some(file) = waiting.take() {
                            sink(Item::StartFile(file))?;
                        }
                    } else if is_child && matches!(name, b"trans-unit" | b"group") {
                        return Err(self.xml.error("a <file> has no <body>"));
                    } else if name == b"tag-defs"
                        && self.xml.namespace_of(&tag) == Some(sdl::NAMESPACE)
                    {
                        self.definitions = Some(TagDefinitions::read(&mut self.xml)?);
                        self.preserve.pop();
                    }
                }
                (name @ (b"trans-unit" | b"group" | b"bin-unit"), None) => {
                    let namespace = self.xml.namespace_of(&tag);
                    if namespace.is_some_and(|name| !name.starts_with(XLIFF_NAMESPACE)) {
                        continue;
                    }
                    let name = String::from_utf8_lossy(name);
                    return Err(self
                        .xml
                        .error(format!("a <{name}> is outside of any <file>")));
                }
                (b"trans-unit", _) => {
                    let unit = self.unit(&tag)?;
                    if let Some(unit) = unit {
                        sink(Item::Unit(Box::new(unit)))?;
                    }
                }
                (name @ (b"group" | b"bin-unit"), _) => {
                    if let Some(group) = self.group(&tag, name == b"bin-unit")? {
                        sink(Item::StartGroup(group))?;
                    }
                }
                _ => {}
            }
        }
    }

    /// Like that of the XML, but keeps track of whitespace.
    fn next(&mut self) -> Result<Node<'x>> {
        let node = self.xml.next()?;
        match &node {
            Node::Start(tag) => {
                let mut preserve = self.preserves_whitespace();
                if !self.config.preserve_whitespace {
                    self.xml.attributes(tag, |name, value| {
                        if name == "xml:space" {
                            preserve = value == "preserve";
                        }
                        true
                    })?;
                }
                self.preserve.push(preserve);
            }
            Node::End => {
                self.preserve.pop();
            }
            _ => {}
        }
        Ok(node)
    }

    fn preserves_whitespace(&self) -> bool {
        self.preserve.last().copied().unwrap_or_default()
    }

    /// Goes to the end of the element that began last.
    fn skip(&mut self) -> Result<()> {
        self.preserve.pop();
        self.xml.skip()
    }

    fn root(&mut self) -> Result<()> {
        let tag = loop {
            match self.next()? {
                Node::Start(tag) => break tag,
                Node::Eof => return Err(self.xml.error("the document has no element")),
                _ => {}
            }
        };
        let mut version = None;
        self.xml.attributes(&tag, |name, value| {
            if name == "version" {
                version = Some(value);
            }
            true
        })?;
        let namespace = self.xml.namespace_of(&tag);
        let is_first = version.is_none_or(|version| version.trim_start().starts_with('1'));
        if local_name(&tag) != b"xliff"
            || !is_first
            || namespace.is_some_and(|name| !name.is_empty() && !name.starts_with(XLIFF_NAMESPACE))
        {
            return Err(self.xml.error("this is not an XLIFF 1.x file"));
        }
        Ok(())
    }

    fn file(&self, tag: &BytesStart<'x>) -> Result<File<'x>> {
        let (mut original, mut source_language) = (None, None);
        let (mut target_language, mut data_type) = (None, None);
        self.xml.attributes(tag, |name, value| {
            match name {
                "original" => original = Some(value),
                "source-language" => source_language = Some(value),
                "target-language" => target_language = Some(value),
                "datatype" => data_type = Some(value),
                _ => {}
            }
            true
        })?;
        let missing = |name| {
            self.xml
                .error(format!("a <file> has no attribute '{name}'"))
        };
        source_language.ok_or_else(|| missing("source-language"))?;
        Ok(File {
            original: original.ok_or_else(|| missing("original"))?,
            data_type,
            target_language: target_language.filter(|language| !language.is_empty()),
            tag: self.xml.span.clone(),
        })
    }

    fn attributes(&self, tag: &BytesStart<'x>) -> Result<Attributes<'x>> {
        let mut attributes = Attributes::default();
        self.xml.attributes(tag, |name, value| {
            match name {
                "id" => attributes.id = Some(value),
                "resname" => attributes.name = Some(value),
                "restype" => attributes.resource_type = Some(value),
                "translate" => attributes.translate = Some(value == "yes"),
                "approved" => attributes.is_approved = value == "yes",
                "merge-trans" => attributes.is_merged = value == "yes",
                "maxwidth" => attributes.sizes.width = Some(value),
                "maxheight" => attributes.sizes.height = Some(value),
                "size-unit" => attributes.sizes.unit = Some(value),
                _ => {}
            }
            true
        })?;
        Ok(attributes)
    }

    fn is_translatable(&self, own: Option<bool>) -> bool {
        own.unwrap_or_else(|| self.groups.last().is_none_or(|(.., translate)| *translate))
    }

    /// Reads the start of a group. There is none if it only says that its units belong together.
    fn group(&mut self, tag: &BytesStart<'x>, is_binary: bool) -> Result<Option<Group<'x>>> {
        let attributes = self.attributes(tag)?;
        if attributes.is_merged && !is_binary {
            return Ok(None);
        }
        if is_binary && attributes.id.is_none() {
            return Err(self.xml.error("a <bin-unit> has no id"));
        }
        let own = attributes.id.clone();
        let own = own.filter(|id| !self.group_ids.contains(id));
        let id = own.unwrap_or_else(|| {
            loop {
                self.group_number += 1;
                let id = Cow::Owned(format!("g{}", self.group_number));
                if !self.group_ids.contains(&id) {
                    break id;
                }
            }
        });
        self.group_ids.insert(id.clone());
        let translate = self.is_translatable(attributes.translate);
        let depth = self.xml.depth - 1;
        self.groups.push((depth, id.clone(), translate));
        let fallback = attributes.id.filter(|_| self.config.fallback_to_id);
        Ok(Some(Group {
            id,
            name: attributes.name.or(fallback),
            group_type: attributes.resource_type,
            sizes: match is_binary {
                true => Sizes::default(),
                false => attributes.sizes,
            },
            context: self.first_context(is_binary)?,
        }))
    }

    /// The context of a group, if it comes first. In a `<bin-unit>` other things can be before it.
    fn first_context(&mut self, is_binary: bool) -> Result<Option<ContextGroup<'x>>> {
        loop {
            let node = self.xml.next()?;
            match node {
                Node::Text(_) => {}
                Node::Start(tag) if local_name(&tag) == b"context-group" => {
                    return Ok(Some(self.context_group(&tag)?));
                }
                Node::Start(tag)
                    if is_binary
                        && !matches!(local_name(&tag), b"bin-unit" | b"note" | b"trans-unit") =>
                {
                    self.xml.skip()?;
                }
                node => {
                    self.xml.unread(node);
                    return Ok(None);
                }
            }
        }
    }

    /// Reads the `<context-group>` that began last.
    fn context_group(&mut self, tag: &BytesStart<'x>) -> Result<ContextGroup<'x>> {
        let outside = self.xml.depth - 1;
        let mut group = ContextGroup::default();
        self.xml.attributes(tag, |name, value| {
            match name {
                "name" => group.name = Some(value),
                "purpose" => group.purpose = Some(value),
                "crc" => group.crc = Some(value),
                _ => {}
            }
            true
        })?;
        let mut text = Cow::Borrowed("");
        while self.xml.depth > outside {
            match self.xml.next()? {
                Node::Start(tag) if local_name(&tag) == b"context" => {
                    let mut context = Context {
                        before: std::mem::take(&mut text),
                        context_type: "".into(),
                        match_mandatory: None,
                        crc: None,
                        value: "".into(),
                    };
                    self.xml.attributes(&tag, |name, value| {
                        match name {
                            "context-type" => context.context_type = value,
                            "match-mandatory" => context.match_mandatory = Some(value),
                            "crc" => context.crc = Some(value),
                            _ => {}
                        }
                        true
                    })?;
                    context.value = self.xml.text()?;
                    group.contexts.push(context);
                }
                Node::Start(_) => self.xml.skip()?,
                Node::Text(next) => super::xml::push(&mut text, next),
                Node::End | Node::Eof => {}
            }
        }
        group.end = text;
        Ok(group)
    }

    fn unit_id(&mut self, tag: &BytesStart<'x>, own: Option<Cow<'x, str>>) -> Result<Cow<'x, str>> {
        let mut id = own.ok_or_else(|| self.xml.error("a <trans-unit> has no id"))?;
        if self.config.use_memoq_guids {
            let guid = self.xml.attribute_of(tag, MEMOQ_NAMESPACE, "segmentguid")?;
            id = guid.unwrap_or(id);
        }
        if self.config.force_unique_ids && !self.unit_ids.insert(id.clone()) {
            let twice = |id: &str| format!("the unit id '{id}' appears more than once");
            let Some((_, group, _)) = self.groups.last() else {
                return Err(self.xml.error(twice(&id)));
            };
            id = format!("{group}-{id}").into();
            if !self.unit_ids.insert(id.clone()) {
                return Err(self.xml.error(twice(&id)));
            }
        }
        Ok(id)
    }

    /// Reads the `<trans-unit>` that began last. There is none if the configuration leaves it out.
    fn unit(&mut self, tag: &BytesStart<'x>) -> Result<Option<Unit<'x>>> {
        let outside = self.xml.depth - 1;
        let attributes = self.attributes(tag)?;
        let id = self.unit_id(tag, attributes.id)?;
        let fallback = self.config.fallback_to_id.then(|| id.clone());
        let mut source: Option<Container<'x>> = None;
        let mut has_seg_source = false;
        let mut has_marks = false;
        let mut extra_id = i32::MAX;
        let mut notes = Vec::new();
        // The depth of the metadata of IWS that a segment has.
        let mut metadata = None;
        let mut unit = Unit {
            id,
            name: attributes.name.or(fallback),
            unit_type: attributes.resource_type,
            sizes: attributes.sizes,
            is_translatable: self.is_translatable(attributes.translate),
            is_approved: attributes.is_approved,
            preserve_whitespace: false,
            coordinates: None,
            source: Container::default(),
            target: None,
            alternatives: Vec::new(),
            context: None,
            notes: Vec::new(),
            places: Places::default(),
        };
        while self.xml.depth > outside {
            let Node::Start(tag) = self.next()? else {
                continue;
            };
            let place = self.xml.span.clone();
            if tag.name().prefix().is_some()
                && let Some(namespace) = self.xml.namespace_of(&tag)
            {
                if namespace.starts_with(MEMOQ_NAMESPACE) {
                    self.skip()?;
                    continue;
                }
                if tag
                    .name()
                    .prefix()
                    .is_some_and(|prefix| prefix.as_ref() == b"iws")
                {
                    match local_name(&tag) {
                        b"segment-metadata" => metadata = Some(self.xml.depth),
                        b"status"
                            if metadata.is_some_and(|depth| depth < self.xml.depth)
                                && unit.target.is_some()
                                && !self.config.translate_finished
                                && self.attribute(&tag, "translation_status")?.as_deref()
                                    == Some("finished") =>
                        {
                            unit.is_translatable = false;
                            unit.is_approved = true;
                        }
                        _ => {}
                    }
                    continue;
                }
                if namespace == sdl::NAMESPACE {
                    if self.config.is_sdl && local_name(&tag) == b"seg" {
                        self.sdl_segment(&tag, &mut unit)?;
                    }
                    continue;
                }
            }
            match local_name(&tag) {
                b"source" if source.is_none() => {
                    let (content, _) = self.content(&mut extra_id)?;
                    unit.preserve_whitespace = self.preserves_here(&tag)?;
                    unit.coordinates = self.attribute(&tag, "coord")?;
                    source = Some(content);
                    unit.places.source = Some(self.element(place.clone()));
                    unit.places.last_source = Some(self.element(place));
                }
                b"seg-source" if !has_seg_source => {
                    has_seg_source = true;
                    let Some(whole) = &mut source else {
                        return Err(self.xml.error("a <seg-source> is before its <source>"));
                    };
                    let (mut content, marks) = self.content(&mut extra_id)?;
                    has_marks |= marks;
                    unit.places.last_source = Some(self.element(place.clone()));
                    if self.config.always_use_seg_source || content.is_segmented_form_of(whole) {
                        content.is_segmented = true;
                        unit.places.source = Some(self.element(place));
                        *whole = content;
                    }
                }
                b"target" if unit.target.is_none() && self.xml.depth == outside + 2 => {
                    let (content, _) = self.content(&mut extra_id)?;
                    unit.preserve_whitespace = self.preserves_here(&tag)?;
                    unit.target = Some(Target {
                        content,
                        state: self.attribute(&tag, "state")?,
                        state_qualifier: self.attribute(&tag, "state-qualifier")?,
                        coordinates: self.attribute(&tag, "coord")?,
                        place: self.element(place),
                    });
                }
                b"alt-trans" => {
                    let segments = match &unit.target {
                        Some(target) => Some(&target.content),
                        None => source.as_ref(),
                    };
                    let has_segment =
                        |id: &Cow<'_, str>| segments.is_some_and(|content| content.has_segment(id));
                    let segment = self.attribute(&tag, "mid")?;
                    let is_known = segment.as_ref().is_none_or(has_segment);
                    let alternative =
                        self.alternative(&tag, segment, &mut extra_id, &mut notes, &mut has_marks)?;
                    if is_known {
                        unit.alternatives.push(alternative);
                    }
                }
                b"note" => notes.push(self.note(&tag)?),
                b"context-group" => {
                    self.preserve.pop();
                    unit.context = Some(self.context_group(&tag)?);
                }
                _ => {}
            }
        }
        unit.source = source.ok_or_else(|| self.xml.error("a <trans-unit> has no <source>"))?;
        let segments = unit.source.parts.iter().filter(|part| part.id.is_some());
        if self.config.skip_unsegmented && !has_marks && segments.count() == 1 {
            return Ok(None);
        }
        notes.sort_by_key(|note| match note.about {
            Some(about) => about,
            None => About::General,
        });
        unit.notes = notes;
        if unit.alternatives.iter().any(|a| a.segment.is_some()) {
            let segments = match &unit.target {
                Some(target) => &target.content,
                None => &unit.source,
            };
            let ids = segments.parts.iter().map(|part| part.id.as_deref());
            let places: HashMap<_, _> = ids.zip(1..).collect();
            unit.alternatives.sort_by_key(|alternative| {
                let segment = alternative.segment.as_deref();
                segment.map_or(0, |id| places.get(&Some(id)).copied().unwrap_or(0))
            });
        }
        super::alternatives::sort(&mut unit.alternatives);
        if self.config.ignore_segmentation {
            unit.source.join();
            if let Some(target) = &mut unit.target {
                target.content.join();
            }
            unit.alternatives
                .retain(|alternative| alternative.segment.is_none());
        }
        Ok(Some(unit))
    }

    fn attribute(&self, tag: &BytesStart<'x>, name: &str) -> Result<Option<Cow<'x, str>>> {
        let mut found = None;
        self.xml.attributes(tag, |known, value| {
            if known == name {
                found = Some(value);
            }
            found.is_none()
        })?;
        Ok(found)
    }

    /// Whether whitespace belongs to the text of an element that has ended.
    fn preserves_here(&self, tag: &BytesStart<'x>) -> Result<bool> {
        let own = self.attribute(tag, "xml:space")?;
        let own = own.filter(|_| !self.config.preserve_whitespace);
        Ok(own.map_or(self.preserves_whitespace(), |own| own == "preserve"))
    }

    /// An element that began at `tag` and has ended.
    fn element(&self, tag: Range<usize>) -> Element {
        Element {
            tag,
            end: self.xml.span.clone(),
        }
    }

    /// Reads the text of the element that began last. The second value says whether it has a
    /// `<mrk>`.
    fn content(&mut self, extra_id: &mut i32) -> Result<(Container<'x>, bool)> {
        let mut reader = ContentReader {
            xml: &mut self.xml,
            definitions: self.definitions.as_ref(),
            extra_id,
            has_marks: false,
            keeps_ids: self.keeps_ids,
        };
        let mut content = reader.read()?;
        let has_marks = reader.has_marks;
        if !self.preserves_whitespace() {
            content.unwrap();
        }
        self.preserve.pop();
        Ok((content, has_marks))
    }

    /// Reads the `<alt-trans>` that began last.
    fn alternative(
        &mut self,
        tag: &BytesStart<'x>,
        segment: Option<Cow<'x, str>>,
        extra_id: &mut i32,
        notes: &mut Vec<Note<'x>>,
        has_marks: &mut bool,
    ) -> Result<Alternative<'x>> {
        let outside = self.xml.depth - 1;
        let score = self.attribute(tag, "match-quality")?;
        let score = score.map_or(0, |score| super::alternatives::score(&score));
        let own_type = self.xml.attribute_of(tag, OKAPI_NAMESPACE, "matchType")?;
        let own_type = own_type.filter(|own| !own.is_empty() && own != "UKNOWN");
        let origin = self.attribute(tag, "origin")?;
        let mut alternative = Alternative {
            segment,
            score,
            origin: origin
                .filter(|origin| !origin.is_empty())
                .unwrap_or("SourceDoc".into()),
            match_type: match own_type {
                Some(own) => Some(own),
                None if self.attribute(tag, "alttranstype")?.as_deref() == Some("accepted") => {
                    Some("ACCEPTED".into())
                }
                None if score > 99 => Some("EXACT".into()),
                None if score > 0 => Some("FUZZY".into()),
                None => None,
            },
            engine: self.xml.attribute_of(tag, OKAPI_NAMESPACE, "engine")?,
            source: None,
            target: None,
            context: None,
        };
        while self.xml.depth > outside {
            let Node::Start(tag) = self.next()? else {
                continue;
            };
            let language = self.attribute(&tag, "xml:lang")?;
            match local_name(&tag) {
                b"source" => {
                    let (content, marks) = self.content(extra_id)?;
                    *has_marks |= marks;
                    alternative.source.get_or_insert((language, content));
                }
                b"target" => {
                    let (content, marks) = self.content(extra_id)?;
                    *has_marks |= marks;
                    if alternative.match_type.is_none() {
                        let state = self.attribute(&tag, "state")?;
                        let qualifier = self.attribute(&tag, "state-qualifier")?;
                        alternative.match_type =
                            super::alternatives::match_type(state.as_deref(), qualifier.as_deref());
                    }
                    alternative.target.get_or_insert((language, content));
                }
                b"note" => notes.push(self.note(&tag)?),
                b"context-group" => {
                    self.preserve.pop();
                    alternative.context = Some(self.context_group(&tag)?);
                }
                b"seg-source" => self.skip()?,
                _ => {}
            }
        }
        Ok(alternative)
    }

    /// Reads the `<note>` that began last.
    fn note(&mut self, tag: &BytesStart<'x>) -> Result<Note<'x>> {
        self.preserve.pop();
        let mut note = Note {
            about: None,
            from: None,
            priority: None,
            text: "".into(),
        };
        self.xml.attributes(tag, |name, value| {
            match name {
                "annotates" => {
                    note.about = match value.as_ref() {
                        "source" => Some(About::Source),
                        "target" => Some(About::Target),
                        "general" => Some(About::General),
                        _ => None,
                    };
                    // Okapi does not look any further.
                    note.about.is_some()
                }
                "from" => {
                    note.from = Some(value);
                    true
                }
                "priority" => {
                    let priority = value.parse().ok();
                    note.priority = priority.filter(|priority| (1..=10).contains(priority));
                    note.priority.is_some()
                }
                _ => true,
            }
        })?;
        note.text = self.xml.text()?;
        Ok(note)
    }

    /// Reads the start of an `<sdl:seg>`, which has the state of a segment.
    fn sdl_segment(&self, tag: &BytesStart<'x>, unit: &mut Unit<'x>) -> Result<()> {
        let state = self.attribute(tag, "conf")?;
        let state = state.filter(|state| !state.is_empty());
        if let (Some(target), Some(state)) = (&mut unit.target, state) {
            const KNOWN: &[&str] = &[
                "Unspecified",
                "RejectedTranslation",
                "RejectedSignOff",
                "Draft",
                "Translated",
                "ApprovedTranslation",
                "ApprovedSignOff",
            ];
            let prefix = if KNOWN.contains(&&*state) {
                "x-sdl-"
            } else {
                "x-"
            };
            target.state = Some(format!("{prefix}{state}").into());
        }
        let id = self.attribute(tag, "id")?.unwrap_or_default();
        let segments = &mut unit.places.sdl_segments;
        segments.push((id.into_owned(), self.xml.span.clone()));
        Ok(())
    }
}

/// Whether the targets of `file` are in the language `target`.
pub(super) fn has_targets_in(file: &File<'_>, target: &str) -> bool {
    let own = file.target_language.as_deref();
    own.is_none_or(|own| same_language(own, target))
}
