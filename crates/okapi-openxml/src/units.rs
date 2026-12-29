//! Turns paragraphs into text units.

use std::borrow::Cow;
use std::ops::Range;

use okapi_core::{Code, CodeFinder, CodeKind, ResourceId, TextFragment, TextUnit};

use crate::block::{Block, Chunk, Container, NestedContent, Piece, Run};
use crate::codes::protect;
use crate::properties::{Property, is_subset};
use crate::source::{CodeSource, Origin, Plan, Role, Source};
use crate::symbols::Namespace;

/// A text unit and how a merge writes it.
pub(crate) struct PlacedUnit<'t> {
    pub unit: TextUnit<'t>,
    pub place: UnitPlace,
    /// How many others it is inside of.
    pub depth: usize,
}

pub(crate) enum UnitPlace {
    /// Without a content if there is no merge.
    Paragraph(Plan),
    /// The start of an element whose text is not in runs.
    Plain(usize),
    /// The place of the value of an attribute.
    Attribute {
        span: Range<usize>,
        /// Whether it is a name, not text that is seen.
        is_name: bool,
    },
    /// The place of an address, whose text already has the escapes of XML.
    Escaped(Range<usize>),
    /// A paragraph mixed with others, so that it cannot be written by itself.
    Scattered(Plan),
}

/// Adds the units of a paragraph at `span` to `units`: its own, unless there is nothing to
/// translate, and then those nested in it. It is inside of `depth` others. What `finder` finds
/// becomes codes. If it `keeps_codes`, there is also a unit for codes alone.
pub(crate) fn units_of<'t>(
    block: Block<'t>,
    id: &str,
    span: &Range<usize>,
    depth: usize,
    keeps_codes: bool,
    finder: Option<&CodeFinder>,
    units: &mut Vec<PlacedUnit<'t>>,
) {
    let content = block.content();
    if content.is_empty() {
        return;
    }
    let runs = content.iter().filter_map(|chunk| match chunk {
        Chunk::Run(run) => Some(run),
        _ => None,
    });
    let base = runs.min_by_key(|run| run.direct.len());
    let base_origin = match base {
        Some(run) => run.origin.clone().filter(|_| !run.is_hidden),
        None => plain_origin(content),
    };
    let base = base.map_or((block.namespace, Vec::new()), |run| {
        (run.namespace, run.direct.clone())
    });
    let is_scattered = block.is_scattered;
    let mut chunks = block.chunks;
    let mut plan = Plan {
        region: block.region,
        claimed: block.claimed,
        missing: block.missing,
        is_displaced: block.is_displaced,
        start: block.emptied,
        base: base_origin,
        ..Plan::default()
    };
    // The paragraph begins and ends with markup.
    let end = chunks.pop();
    let mut chunks = chunks.into_iter();
    if let Some(Chunk::Markup(source)) = chunks.next() {
        plan.start.append(source);
    }
    let mut builder = Builder {
        plan,
        silent: Source::default(),
        base,
        text: Cow::Borrowed(""),
        codes: Vec::new(),
        open: Vec::new(),
        last_code: 0,
        has_text: false,
        has_base: false,
    };
    let place = units.len();
    let mut nested = Vec::new();
    for chunk in chunks {
        match chunk {
            Chunk::Markup(source) => builder.markup("tags", source),
            Chunk::Run(run) => builder.run(run, None, 0, &mut nested),
            Chunk::Container(container) if container.chunks.is_empty() => {
                builder.placeholder("tags", Role::Between, container.start);
            }
            Chunk::Container(container) => builder.container(container, &mut nested),
        }
    }
    builder.close_to(0);
    let mut plan = builder.plan;
    plan.end = builder.silent;
    if let Some(Chunk::Markup(source)) = end {
        plan.end.append(source);
    }
    let has_text = builder.has_text;
    let mut source = TextFragment {
        text: builder.text,
        codes: builder.codes,
    };
    for (number, content) in nested {
        let id = format!("{id}-sub{number}");
        match content {
            NestedContent::Block(block) => {
                units_of(block, &id, span, depth + 1, false, finder, units);
            }
            NestedContent::Attribute {
                text,
                is_name,
                span: place,
            } => {
                let text = TextFragment::plain(text);
                let protected = finder.and_then(|finder| protect(finder, &text));
                let text = protected.map_or(text, |(text, _)| text);
                units.push(PlacedUnit {
                    unit: TextUnit::new(ResourceId::named(id), text, span.clone()),
                    place: UnitPlace::Attribute {
                        span: place,
                        is_name,
                    },
                    depth: depth + 1,
                });
            }
        }
    }
    let keeps_codes = keeps_codes && !source.codes.is_empty();
    if has_text || keeps_codes || units.len() > place {
        if let Some((protected, before)) = finder.and_then(|finder| protect(finder, &source)) {
            source = protected;
            plan.unprotected = Some(Box::new(before));
        }
        let unit = TextUnit::new(ResourceId::named(id), source, span.clone());
        let place_of_unit = match is_scattered {
            true => UnitPlace::Scattered(plan),
            false => UnitPlace::Paragraph(plan),
        };
        let unit = PlacedUnit {
            unit,
            place: place_of_unit,
            depth,
        };
        units.insert(place, unit);
    }
}

/// A run without formatting inside a link or such.
fn plain_origin(chunks: &[Chunk<'_>]) -> Option<Box<Origin>> {
    chunks.iter().find_map(|chunk| match chunk {
        Chunk::Markup(_) => None,
        Chunk::Run(run) => run
            .origin
            .clone()
            .filter(|_| run.direct.is_empty() && !run.is_hidden),
        Chunk::Container(container) => plain_origin(&container.chunks),
    })
}

/// The number and the content of what is nested in a paragraph.
type NestedList<'t> = Vec<(u32, NestedContent<'t>)>;

type Formatting = (Namespace, Vec<Property>);

struct Builder<'t> {
    /// The formatting that needs no codes: that of the text with the least of it.
    base: Formatting,
    text: Cow<'t, str>,
    codes: Vec<Code<'t>>,
    /// The codes that are open.
    open: Vec<OpenCode<'t>>,
    last_code: u32,
    has_text: bool,
    /// Whether any text needs no code. The first says how a merge writes such text.
    has_base: bool,
    plan: Plan,
    /// Tokens that no text or code stands for. They go before the next code that is not in
    /// a run, which makes no difference for them.
    silent: Source,
}

struct OpenCode<'t> {
    id: u32,
    name: &'t str,
    formatting: Formatting,
    /// What to write at its end if it stands for an element.
    end: Option<Source>,
    /// Its place in the plan if no text says yet how a merge writes text directly in it.
    unknown: Option<usize>,
}

impl<'t> Builder<'t> {
    fn code(&mut self, id: u32, kind: CodeKind, data: String, role: Role, source: Source) {
        let silent = match role {
            Role::InRun => Source::default(),
            _ => std::mem::take(&mut self.silent),
        };
        self.plan.codes.push(CodeSource {
            role,
            silent,
            source,
        });
        self.codes.push(Code {
            id,
            kind,
            paired: kind != CodeKind::Placeholder,
            ..Code::placeholder(self.text.len(), "", data)
        });
    }

    fn placeholder(&mut self, name: &str, role: Role, source: Source) {
        self.last_code += 1;
        let id = self.last_code;
        let data = format!("<{name}{id}/>");
        self.code(id, CodeKind::Placeholder, data, role, source);
    }

    /// Markup between texts. Before the first text it is not worth a code.
    fn markup(&mut self, name: &str, source: Source) {
        if !self.text.is_empty() || !self.codes.is_empty() {
            return self.placeholder(name, Role::Between, source);
        }
        self.plan.start.append(std::mem::take(&mut self.silent));
        self.plan.start.append(source);
    }

    /// Opens a code for an element from `start` to `end`, or for formatting without them.
    fn open(
        &mut self,
        name: &'t str,
        formatting: Formatting,
        origin: Option<Box<Origin>>,
        element: Option<(Source, Source)>,
    ) {
        self.last_code += 1;
        let id = self.last_code;
        let data = format!("<{name}{id}>");
        let mut unknown = None;
        let end = match element {
            Some((start, end)) => {
                unknown = Some(self.plan.codes.len());
                self.code(id, CodeKind::Open, data, Role::OpenContainer(origin), start);
                Some(end)
            }
            None => {
                let role = Role::OpenFormat(origin);
                self.code(id, CodeKind::Open, data, role, Source::default());
                None
            }
        };
        self.open.push(OpenCode {
            id,
            name,
            formatting,
            end,
            unknown,
        });
    }

    /// Closes codes until only `depth` are open.
    fn close_to(&mut self, depth: usize) {
        while self.open.len() > depth {
            let Some(OpenCode { id, name, end, .. }) = self.open.pop() else {
                return;
            };
            let data = format!("</{name}{id}>");
            let (role, source) = match end {
                Some(end) => (Role::CloseContainer, end),
                None => (Role::CloseFormat, Source::default()),
            };
            self.code(id, CodeKind::Close, data, role, source);
        }
    }

    fn container(&mut self, container: Container<'t>, nested: &mut NestedList<'t>) {
        let formatting = match container.chunks.first() {
            Some(Chunk::Run(run)) => (run.namespace, run.direct.clone()),
            _ => (container.namespace, Vec::new()),
        };
        // Until there is text directly in it.
        let origin = self.plan.base.clone();
        let element = (container.start, container.end);
        self.open(container.name, formatting, origin, Some(element));
        let depth = self.open.len();
        let mut chunks = container.chunks.into_iter().peekable();
        let mut is_first = true;
        while let Some(chunk) = chunks.next() {
            match chunk {
                // There is no markup directly in containers.
                Chunk::Markup(_) => {}
                Chunk::Run(run) => {
                    let next = match chunks.peek() {
                        Some(Chunk::Run(next)) if is_first => Some(next.direct.as_slice()),
                        _ => None,
                    };
                    self.run(run, next, depth, nested);
                }
                Chunk::Container(container) => self.container(container, nested),
            }
            is_first = false;
        }
        self.close_to(depth - 1);
    }

    /// Adds a run. `next` is the formatting of the one that follows if this is the first in
    /// a container. The first `depth` codes stay open.
    fn run(
        &mut self,
        run: Run<'t>,
        next: Option<&[Property]>,
        depth: usize,
        nested: &mut NestedList<'t>,
    ) {
        let is_visible = run.has_visible_text();
        let has_text = run.has_text();
        let items = run.nested.into_iter();
        nested.extend(items.map(|item| (item.number, item.content)));
        self.silent.append(run.before);
        if !is_visible {
            match has_text {
                true => self.placeholder("run", Role::Between, run.whole),
                false => self.markup("run", run.whole),
            }
            self.silent.append(run.after);
            return;
        }
        self.has_text = true;
        let formatting = (run.namespace, run.direct);
        while let Some(last) = self.open.last().filter(|_| self.open.len() > depth) {
            if is_subset(&last.formatting.1, &formatting.1) {
                break;
            }
            self.close_to(self.open.len() - 1);
        }
        let ends_here = next.is_some_and(|next| !is_subset(next, &formatting.1));
        let is_plain = self.base == formatting
            || self
                .open
                .last()
                .is_some_and(|last| last.formatting == formatting);
        if ends_here || !is_plain {
            self.open("run", formatting, run.origin, None);
        } else {
            self.write_like(run.origin);
        }
        for piece in run.body {
            match piece {
                Piece::Markup(source) => self.placeholder("tags", Role::InRun, source),
                Piece::Text(text) if self.text.is_empty() => self.text = text,
                Piece::Text(text) => self.text.to_mut().push_str(&text),
            }
        }
        self.silent.append(run.after);
    }

    /// Notes how a merge writes text that needs no code of its own here, unless other text
    /// said so before.
    fn write_like(&mut self, origin: Option<Box<Origin>>) {
        match self.open.last_mut() {
            Some(last) => {
                if let Some(code) = last.unknown.take() {
                    self.plan.codes[code].role = Role::OpenContainer(origin);
                }
            }
            None if self.has_base => {}
            None => {
                self.has_base = true;
                self.plan.base = origin;
            }
        }
    }
}
