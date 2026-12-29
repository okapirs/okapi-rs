use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use okapi_core::{
    Event, Filter, FilterError, Group, Note, Pattern, Place, ResourceId, Section, Subdocument,
    TextUnit, UnitMeta,
};

use crate::config::{Config, Rules};
use crate::parser::{Handler, Scalar, ScalarKind};
use crate::text;

/// Turns parser callbacks into events.
///
/// Notes, identifiers and the like apply to the units of their object, whichever
/// comes first. Only when such rules exist are events held back; otherwise they
/// go straight to the sink.
pub struct Extractor<'r, 'a> {
    config: &'r Config,
    rules: &'r Rules,
    subfilter: Option<&'r dyn Filter>,
    sink: &'r mut dyn FnMut(Event<'a>),
    /// What stopped the subfilter.
    error: Option<FilterError>,
    held: Option<Held<'a>>,
    units: u32,
    groups: u32,
    sections: u32,
    /// The key waiting for its value.
    key: Option<Cow<'a, str>>,
    containers: Vec<Container<'a>>,
    /// The position in each open list, as Okapi counts it.
    list_positions: Vec<i32>,
}

struct Container<'a> {
    group: u32,
    key: Option<Cow<'a, str>>,
    is_list: bool,
}

#[derive(Default)]
struct Held<'a> {
    events: Vec<Event<'a>>,
    /// Indices into `events` of the units each open object may still describe.
    pending: Vec<usize>,
    outer_pending: Vec<Vec<usize>>,
    meta: UnitMeta,
    /// Where in `meta.context` each name is.
    context: HashMap<String, usize>,
    id: Option<String>,
    id_stack: Vec<Id>,
}

/// The identifier of an open object.
struct Id {
    id: String,
    depth: usize,
    /// The greatest depth up to here in the stack.
    deepest: usize,
}

impl Held<'_> {
    fn id_path(&self) -> String {
        let ids: Vec<_> = self.id_stack.iter().map(|id| id.id.as_str()).collect();
        ids.join("/")
    }

    fn push_id(&mut self, id: String, depth: usize) {
        let deepest = self
            .id_stack
            .last()
            .map_or(depth, |id| id.deepest.max(depth));
        self.id_stack.push(Id { id, depth, deepest });
    }

    /// Forgets the identifiers found at `depth` or deeper.
    fn drop_ids(&mut self, depth: usize) {
        let kept = self.id_stack.iter().rposition(|id| id.deepest < depth);
        let rest = self.id_stack.split_off(kept.map_or(0, |last| last + 1));
        for id in rest.into_iter().filter(|id| id.depth < depth) {
            self.push_id(id.id, id.depth);
        }
    }
}

impl<'r, 'a> Extractor<'r, 'a> {
    pub fn new(
        config: &'r Config,
        rules: &'r Rules,
        subfilter: Option<&'r dyn Filter>,
        sink: &'r mut dyn FnMut(Event<'a>),
    ) -> Self {
        Self {
            config,
            rules,
            subfilter,
            sink,
            error: None,
            held: rules.describe_units().then(Held::default),
            units: 0,
            groups: 0,
            sections: 0,
            key: None,
            containers: Vec::new(),
            list_positions: Vec::new(),
        }
    }

    pub fn finish(self) -> Result<(), FilterError> {
        for event in self.held.into_iter().flat_map(|held| held.events) {
            (self.sink)(event);
        }
        self.error.map_or(Ok(()), Err)
    }

    fn emit(&mut self, event: Event<'a>) {
        match &mut self.held {
            Some(held) => held.events.push(event),
            None => (self.sink)(event),
        }
    }

    fn start_container(&mut self, is_list: bool) {
        let key = self.key.take();
        self.groups += 1;
        self.containers.push(Container {
            group: self.groups,
            is_list: is_list && key.is_some(),
            key,
        });
        self.emit(Event::StartGroup(Group {
            id: ResourceId::group(self.groups),
            name: None,
            meta: None,
        }));
    }

    fn end_container(&mut self) {
        self.containers.pop();
        self.emit(Event::EndGroup);
    }

    /// The name rules are matched against: the key, or the path to it.
    fn path(&mut self, key: Option<Cow<'a, str>>) -> Option<Cow<'a, str>> {
        if !self.config.use_full_key_path {
            return match self.containers.last() {
                Some(list) if list.is_list => list.key.clone(),
                _ => key,
            };
        }
        let mut path = String::new();
        for name in self
            .containers
            .iter()
            .filter_map(|container| container.key.as_deref())
        {
            path.push('/');
            path.push_str(name);
        }
        match (key, self.list_positions.last_mut()) {
            (Some(key), _) if key.is_empty() => {}
            (Some(key), _) => {
                path.push('/');
                path.push_str(&key);
            }
            (None, Some(position)) => {
                *position += 1;
                for position in &self.list_positions {
                    let _ = write!(path, "/array:{position}");
                }
            }
            (None, None) => {}
        }
        if !self.config.leading_slash && path.starts_with('/') {
            path.remove(0);
        }
        Some(Cow::Owned(path))
    }

    /// Uses `value` to describe units if a rule says so.
    fn describe(&mut self, value: Scalar<'a>, key: &Option<Cow<'a, str>>, path: &str) -> bool {
        let Some(held) = &mut self.held else {
            return false;
        };
        let matches =
            |rule: &Option<Pattern>| rule.as_ref().is_some_and(|rule| rule.is_match(path));
        let content = || text::decode_unicode_only(value.raw).into_owned();
        if matches(&self.rules.max_width) {
            held.meta.max_width = Some(content());
        } else if value.kind == ScalarKind::Other {
            return false;
        } else if matches(&self.rules.id) {
            let id = content();
            if self.config.use_id_stack {
                held.push_id(id.clone(), self.containers.len());
            }
            held.id = Some(id);
        } else if matches(&self.rules.note) {
            let from = key.as_deref().map(str::to_owned);
            held.meta.notes.push(Note {
                annotates_source: true,
                from,
                text: content(),
            });
        } else if matches(&self.rules.meta) {
            let name = match self.config.use_id_stack {
                true => key.as_deref().unwrap_or_default(),
                false => path,
            };
            // A repeated name replaces the earlier value.
            let context = &mut held.meta.context;
            match held.context.get(name) {
                Some(&known) => context[known].1 = content(),
                None => {
                    held.context.insert(name.to_owned(), context.len());
                    context.push((name.to_owned(), content()));
                }
            }
        } else {
            return false;
        }
        true
    }

    fn is_extracted(&self, path: Option<&str>) -> bool {
        let matches = |rule: &Pattern| path.is_some_and(|path| rule.is_match(path));
        match (&self.rules.extraction, path) {
            (Some(rule), Some(_)) => matches(rule),
            _ => {
                self.config.extract_all_pairs != self.rules.exceptions.as_ref().is_some_and(matches)
            }
        }
    }
}

impl<'a> Extractor<'_, 'a> {
    /// Extracts the document in a value.
    fn subdocument(&mut self, filter: &dyn Filter, value: Scalar<'a>, path: Option<Cow<'a, str>>) {
        if self.error.is_some() {
            return;
        }
        self.sections += 1;
        let group = self.containers.last().map(|container| container.group);
        let section = Section::new(group, self.sections);
        // As Java writes it.
        let name = path.unwrap_or("null".into());
        let content = text::decode_all(value.raw);
        self.emit(Event::StartSubdocument(Subdocument {
            section,
            name: name.clone(),
            span: value.offset..value.offset + value.raw.len(),
            content: content.clone(),
        }));
        let mut unnamed = 0;
        let mut each = |mut event: Event<'a>| {
            let own_name = match &mut event {
                Event::TextUnit(unit) => Some(&mut unit.name),
                Event::StartGroup(group) => Some(&mut group.name),
                Event::DocumentPart => None,
                _ => return self.emit(event),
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
            if let Event::TextUnit(unit) = &mut event {
                if !self.config.use_key_as_name {
                    unit.name = None;
                }
                if let Some(held) = &mut self.held {
                    held.pending.push(held.events.len());
                }
            }
            self.emit(event);
        };
        let result = match &content {
            Cow::Borrowed(content) => filter.extract_section(section, content, &mut each),
            Cow::Owned(content) => {
                filter.extract_section(section, content, &mut |event| each(event.into_owned()))
            }
        };
        if let Err(error) = result {
            self.error.get_or_insert(error);
        }
        self.emit(Event::EndSubdocument);
    }
}

impl<'a> Handler<'a> for Extractor<'_, 'a> {
    fn key(&mut self, key: Scalar<'a>) {
        self.key = Some(text::decode_unicode_only(key.raw));
    }

    fn value(&mut self, value: Scalar<'a>) {
        let key = self.key.take();
        if key.is_none() && !self.config.extract_standalone {
            return;
        }
        let path = self.path(key.clone());
        if path
            .as_deref()
            .is_some_and(|path| self.describe(value, &key, path))
            || value.kind == ScalarKind::Other
            || !self.is_extracted(path.as_deref())
        {
            return;
        }

        if let Some(filter) = self.subfilter
            && let rule = self.rules.subfilter.as_ref()
            && rule.is_none_or(|rule| path.as_deref().is_some_and(|path| rule.is_match(path)))
        {
            return self.subdocument(filter, value, path);
        }

        let mut source = text::decode(value);
        if let Some(finder) = &self.rules.code_finder {
            source = finder.apply(source, |found| {
                let mut encoded = String::new();
                text::encode(
                    found,
                    b'"',
                    self.config.escape_forward_slashes,
                    &mut encoded,
                );
                encoded
            });
        }
        self.units += 1;
        let span = value.offset..value.offset + value.raw.len();
        let unit = TextUnit {
            name: path.filter(|_| self.config.use_key_as_name),
            place: Place::Quoted,
            ..TextUnit::new(ResourceId::text_unit(self.units), source, span)
        };
        if let Some(held) = &mut self.held {
            held.pending.push(held.events.len());
        }
        self.emit(Event::TextUnit(unit));
    }

    fn start_object(&mut self) {
        if let Some(held) = &mut self.held {
            held.outer_pending.push(std::mem::take(&mut held.pending));
        }
        self.start_container(false);
    }

    fn end_object(&mut self) {
        let depth = self.containers.len();
        if let Some(held) = &mut self.held {
            let mut units = std::mem::take(&mut held.pending);
            let described = held.id.is_some() || held.meta != UnitMeta::default();
            if described && !units.is_empty() {
                let name = held.id.take().map(|id| match self.config.use_id_stack {
                    true => held.id_path(),
                    false => id,
                });
                let mut meta = std::mem::take(&mut held.meta);
                held.context.clear();
                if self.config.use_id_stack {
                    let ids = held.id_path();
                    for (name, _) in &mut meta.context {
                        *name = format!("{ids}/{name}");
                    }
                }
                if meta.max_width.is_some() && !self.config.max_width_unit.is_empty() {
                    meta.size_unit = Some(self.config.max_width_unit.clone());
                }
                let meta = (meta != UnitMeta::default()).then(|| Arc::new(meta));
                for index in units.drain(..) {
                    if let Event::TextUnit(unit) = &mut held.events[index] {
                        unit.meta.clone_from(&meta);
                        if let Some(name) = &name {
                            unit.name = Some(Cow::Owned(name.clone()));
                        }
                    }
                }
            }
            // Units nothing here describes may belong to the enclosing object.
            let mut outer = held.outer_pending.pop().unwrap_or_default();
            if outer.len() < units.len() {
                std::mem::swap(&mut outer, &mut units);
            }
            outer.append(&mut units);
            held.pending = outer;
            held.drop_ids(depth);
        }
        self.end_container();
    }

    fn start_list(&mut self) {
        if let Some(position) = self.list_positions.last_mut() {
            *position += 1;
        }
        self.list_positions.push(-1);
        self.start_container(true);
    }

    fn end_list(&mut self) {
        self.list_positions.pop();
        self.end_container();
    }
}
