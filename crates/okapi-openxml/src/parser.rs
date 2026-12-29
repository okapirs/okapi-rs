//! Reads paragraphs. This follows Okapi closely, even where tokens are in places where
//! they should not be: the texts and their numbers depend on it.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use crate::block::{
    Block, Chunk, Container, Moved, Nested, NestedContent, Optimisation, Piece, Run,
};
use crate::colors;
use crate::config::WordConfig;
use crate::numbering::{ListLevel, ParagraphList};
use crate::palette::{ColorAttributes, Palette};
use crate::properties::{
    self, Fonts, Property, Value, contains, is_ignored, minify, read_properties,
};
use crate::slide_styles::ListStyle;
use crate::source::{Origin, Source};
use crate::styles::Styles;
use crate::symbols::{Namespace, Symbol, Symbols};
use crate::tokens::{Cursor, Kind, Tokens};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// How deep paragraphs, fields and links can be inside each other. Word allows less. In a
/// debug build, twice as many could take the whole stack of a thread.
const MAX_DEPTH: usize = 100;

/// The name of the bookmark that Word sets where a document was edited last.
const LAST_EDIT: &str = "_GoBack";

/// How to read a paragraph.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mode<'s> {
    pub styles: TextStyles<'s>,
    pub optimisation: Optimisation,
}

/// What text looks like without any formatting of its own.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TextStyles<'s> {
    /// Not known, as in DrawingML outside of presentations, where Okapi does not look for it.
    None,
    /// The styles of a Word document.
    Word(&'s Styles),
    /// The formatting for the paragraphs of a shape in a presentation.
    Shape(&'s ListStyle),
}

impl TextStyles<'_> {
    /// `paragraph_style` is the level of a paragraph in a shape.
    fn inherited(
        self,
        paragraph_style: Option<Symbol>,
        style: Option<Symbol>,
    ) -> std::result::Result<Rc<[Property]>, String> {
        match self {
            Self::None => Ok(Rc::default()),
            Self::Word(styles) => styles.combined(paragraph_style, style),
            Self::Shape(style) => style.of_level(paragraph_style),
        }
    }
}

/// Formatting as it is written, before the text is known.
#[derive(Debug)]
struct Format {
    direct: Vec<Property>,
    style: Option<Symbol>,
    inherited: Rc<[Property]>,
    fonts: Fonts,
    /// Nothing if neither the text nor a style says it.
    is_hidden: Option<bool>,
}

/// What makes a [`Format`]: the style of the paragraph, the XML, what the prefixes mean
/// there, and whether there are styles or the place of the properties from a shape. The
/// format keeps those, so that no others can have their place.
type FormatKey<'t> = (Option<Symbol>, &'t str, u32, usize);

/// Ranges of tokens that start and end in different elements.
#[derive(Debug, Default)]
pub(crate) struct Ranges<'t> {
    bookmark: Option<Cow<'t, str>>,
    moved_to: Option<Cow<'t, str>>,
    /// What text that was moved away ended.
    crossed_parent: bool,
    crossed_row: bool,
    crossed_table: bool,
}

pub(crate) struct Parser<'t, 'p> {
    pub tokens: &'p Tokens<'t>,
    symbols: &'p mut Symbols,
    config: &'p WordConfig,
    /// The colors of an Excel document.
    pub palette: Option<&'p Palette>,
    is_east_asian: bool,
    formats: HashMap<FormatKey<'t>, Rc<Format>>,
    /// How many texts are nested in the current paragraph so far.
    nested: u32,
    depth: usize,
    /// Whether to note where everything is, for a merge.
    keeps_sources: bool,
    /// Whether the paragraph that is read has tokens of others, or the other way round.
    is_scattered: bool,
    /// Whether text was moved from or to a place inside of the last paragraph.
    pub is_crossed: bool,
    /// The last run that a field took from the next paragraph.
    claimed: Option<Range<usize>>,
}

/// What the properties of a paragraph say.
#[derive(Default)]
struct ParagraphProperties {
    style: Option<Symbol>,
    /// Whether the end of the paragraph is deleted.
    joins_next: bool,
    list: ListLevel,
}

impl ParagraphProperties {
    fn list(&self) -> ParagraphList {
        ParagraphList {
            style: self.style,
            own: self.list,
        }
    }
}

/// What runs leave to the paragraph around them.
#[derive(Default)]
struct Carried {
    /// Tokens after the paragraph, beginning with its end.
    deferred: Vec<usize>,
    /// The run at the start of a next paragraph that belongs to this one.
    claimed: Option<Range<usize>>,
    /// Whether the end of a paragraph is deleted.
    joins_next: bool,
}

/// A block that is not complete.
#[derive(Default)]
struct OpenBlock<'t> {
    block: Block<'t>,
    has_markup: bool,
    /// The tokens of the markup.
    source: Source,
}

impl<'t> OpenBlock<'t> {
    fn flush(&mut self) {
        if std::mem::take(&mut self.has_markup) {
            let source = std::mem::take(&mut self.source);
            self.block.chunks.push(Chunk::Markup(source));
        }
    }

    fn add(&mut self, chunks: impl IntoIterator<Item = Chunk<'t>>) {
        for chunk in chunks {
            self.flush();
            self.block.chunks.push(chunk);
        }
    }

    fn finish(mut self, optimisation: Optimisation) -> Block<'t> {
        self.flush();
        self.block.optimisation = optimisation;
        self.block
    }
}

/// Joins runs that look the same.
struct Merger<'t, 's> {
    styles: TextStyles<'s>,
    paragraph_style: Option<Symbol>,
    complete: Vec<Chunk<'t>>,
    current: Option<Run<'t>>,
}

impl<'t, 's> Merger<'t, 's> {
    fn new(styles: TextStyles<'s>) -> Self {
        Self {
            styles,
            paragraph_style: None,
            complete: Vec::new(),
            current: None,
        }
    }

    fn add(&mut self, run: Run<'t>) -> std::result::Result<(), String> {
        match &mut self.current {
            Some(current) if current.goes_with(&run) => {
                current.append(run);
                current.inherited = self.styles.inherited(self.paragraph_style, current.style)?;
            }
            current => {
                let complete = current.replace(run);
                self.complete.extend(complete.map(Chunk::Run));
            }
        }
        Ok(())
    }

    fn take(&mut self) -> Vec<Chunk<'t>> {
        self.complete.extend(self.current.take().map(Chunk::Run));
        std::mem::take(&mut self.complete)
    }
}

/// A run that is not complete.
struct OpenRun<'t, 's> {
    run: Run<'t>,
    mode: Mode<'s>,
    format: Rc<Format>,
    /// Whether its formatting says that it is not to be translated, the last if there are
    /// several, or nothing yet.
    is_hidden: Option<bool>,
    /// What comes next in the body. Markup can stand before the text.
    text: Cow<'t, str>,
    has_markup: bool,
    /// The tokens of the markup, and before that those that make no difference for the text.
    source: Source,
    /// Those among the deferred tokens of a field that make no difference for the text.
    waiting: Vec<Range<usize>>,
    /// The start of a run that a field takes from the next paragraph.
    claim: Option<usize>,
    carried: Carried,
    ranges: Ranges<'t>,
    fields: usize,
}

impl OpenRun<'_, '_> {
    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.run.body.push(Piece::Text(text));
        }
    }

    fn flush_markup(&mut self) {
        if std::mem::take(&mut self.has_markup) {
            let source = std::mem::take(&mut self.source);
            self.run.body.push(Piece::Markup(source));
        }
    }

    fn finish(&mut self, is_east_asian: bool) {
        self.flush_text();
        self.flush_markup();
        let format = &*self.format;
        let run = &mut self.run;
        run.style = format.style;
        run.is_hidden = self.is_hidden.unwrap_or(false);
        run.inherited = Rc::clone(&format.inherited);
        run.fonts = format.fonts;
        let text = run.body.iter().find_map(|piece| match piece {
            Piece::Text(text) => Some(text),
            Piece::Markup(_) => None,
        });
        if let Some(text) = text.filter(|_| matches!(self.mode.styles, TextStyles::Word(_))) {
            run.fonts.detect(text, is_east_asian);
        }
        // Bold text in a complex script, such as Arabic, has another property for that
        // than other text.
        let is_unused = |property: &Property| {
            property.name.0 == Namespace::WORD
                && match property.name.1 {
                    Symbol::BOLD | Symbol::ITALIC | Symbol::SIZE => {
                        !run.fonts.is_used_for_other_scripts()
                    }
                    Symbol::BOLD_COMPLEX | Symbol::ITALIC_COMPLEX | Symbol::SIZE_COMPLEX => {
                        !run.fonts.is_used_for_complex_scripts()
                    }
                    _ => false,
                }
                && (format.inherited.contains(property)
                    || !contains(&format.inherited, property.name))
        };
        let direct = format.direct.iter().copied();
        run.direct = direct.filter(|property| !is_unused(property)).collect();
    }
}

impl<'t, 'p> Parser<'t, 'p> {
    pub fn new(
        tokens: &'p Tokens<'t>,
        symbols: &'p mut Symbols,
        config: &'p WordConfig,
        is_east_asian: bool,
        keeps_sources: bool,
    ) -> Self {
        Self {
            tokens,
            symbols,
            config,
            palette: None,
            is_east_asian,
            formats: HashMap::new(),
            nested: 0,
            depth: 0,
            keeps_sources,
            is_scattered: false,
            is_crossed: false,
            claimed: None,
        }
    }

    pub fn symbols(&self) -> &Symbols {
        self.symbols
    }

    fn keep(&self, source: &mut Source, tokens: Range<usize>) {
        if self.keeps_sources {
            source.add(tokens);
        }
    }

    /// Notes the whole element that starts at `token`.
    fn keep_element(&self, source: &mut Source, token: usize) {
        self.keep(source, token..self.tokens.partner(token) + 1);
    }

    /// Reads the paragraph that starts at `start`, the token before those in `cursor`.
    pub fn paragraph(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        mode: Mode<'_>,
    ) -> Result<Block<'t>> {
        self.nested = 0;
        self.is_crossed = false;
        self.block(start, cursor, mode)
    }

    fn fail<T>(&self, token: usize, message: &str) -> Result<T> {
        Err((self.tokens.span(token).start, message.to_owned()))
    }

    fn enter(&mut self, token: usize) -> Result<()> {
        self.depth += 1;
        match self.depth > MAX_DEPTH {
            true => self.fail(token, "elements are too deep inside each other"),
            false => Ok(()),
        }
    }

    fn block(&mut self, start: usize, cursor: &mut Cursor, mode: Mode<'_>) -> Result<Block<'t>> {
        let claimed = self.claimed.take();
        let outer = std::mem::take(&mut self.is_scattered);
        let mut block = self.read_block(start, cursor, mode)?;
        block.is_scattered = std::mem::replace(&mut self.is_scattered, outer);
        match claimed {
            Some(run) if block.region.contains(&run.start) => block.missing = Some(run),
            _ => self.claimed = self.claimed.take().or(claimed),
        }
        if block.claimed.is_some() {
            self.claimed.clone_from(&block.claimed);
        }
        Ok(block)
    }

    fn read_block(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        mode: Mode<'_>,
    ) -> Result<Block<'t>> {
        self.enter(start)?;
        let tokens = self.tokens;
        let mut open = OpenBlock {
            has_markup: true,
            block: Block {
                namespace: tokens.namespace(start),
                region: start..start,
                head: start + 1,
                ..Block::default()
            },
            source: Source::default(),
        };
        self.keep(&mut open.source, start..start + 1);
        // Tokens that make no difference for the text.
        let mut silent = Source::default();
        let mut merger = Merger::new(mode.styles);
        let mut style = None;
        let mut carried = Carried::default();
        let mut ranges = Ranges::default();
        while let Some(token) = cursor.next() {
            let kind = tokens.kind(token);
            let is_start = kind == Kind::Start;
            match tokens.local(token) {
                "pPr" if is_start => {
                    let properties = self.paragraph_properties(token)?;
                    style = properties.style;
                    open.block.list = properties.list();
                    carried.joins_next |= properties.joins_next;
                    open.has_markup = true;
                    self.keep_element(&mut open.source, token);
                    let mut between = open.block.head..token;
                    if open.block.chunks.is_empty() && between.all(|token| tokens.is_blank(token)) {
                        open.block.head = tokens.partner(token) + 1;
                    }
                    merger.paragraph_style = style;
                    cursor.skip_to(tokens.partner(token));
                }
                "r" if self.starts_run(token) => {
                    if let Some(mut run) = self.run(token, cursor, mode, style, &mut carried)? {
                        run.before = std::mem::take(&mut silent);
                        let added = merger.add(run);
                        added.map_err(|message| (tokens.span(token).start, message))?;
                    }
                    let mut deferred = carried.deferred.iter();
                    if deferred
                        .next()
                        .is_some_and(|&token| tokens.ends(token, "p"))
                    {
                        open.add(merger.take());
                        open.has_markup = true;
                        let end = carried.deferred[0];
                        self.keep(&mut open.source, end..end + 1);
                        open.block.region.end = end + 1;
                        open.block.claimed = carried.claimed.take();
                        open.block.deferred = carried.deferred.split_off(1);
                        open.block.joins_next = carried.joins_next;
                        self.depth -= 1;
                        return Ok(open.finish(mode.optimisation));
                    }
                }
                "br" | "cr" if self.breaks_text(token, &mut merger) => {
                    cursor.skip_to(tokens.partner(token));
                }
                "hyperlink" | "smartTag" | "sdt" if is_start => {
                    open.add(merger.take());
                    let before = std::mem::take(&mut silent);
                    let container =
                        self.container(token, before, cursor, mode, style, &mut carried)?;
                    open.add([container]);
                }
                "fldSimple" if is_start => {
                    open.add(merger.take());
                    open.has_markup = true;
                    open.source.append(std::mem::take(&mut silent));
                    self.keep(&mut open.source, token..token + 1);
                    while let Some(inner) = cursor.next() {
                        self.keep(&mut open.source, inner..inner + 1);
                        if tokens.ends_like(inner, token) {
                            break;
                        }
                    }
                    open.flush();
                }
                "rPr" | "endParaRPr" if is_start => {
                    open.add(merger.take());
                    if open.block.chunks.is_empty() {
                        open.flush();
                    }
                    open.has_markup = true;
                    open.source.append(std::mem::take(&mut silent));
                    self.keep_element(&mut open.source, token);
                    cursor.skip_to(tokens.partner(token));
                }
                _ if self.skip_revision(token, cursor, &mut ranges, tokens.local(start))? => {
                    if self.is_marker(token) {
                        self.keep_element(&mut silent, token);
                    }
                    if let Some(moved) = ranges.crossed() {
                        self.is_crossed = true;
                        open.block.moved = Some(moved);
                        open.block.region.end = start + 1;
                        self.depth -= 1;
                        return Ok(open.finish(Optimisation::None));
                    }
                }
                _ if tokens.is_blank(token) => {}
                _ => {
                    open.add(merger.take());
                    let is_end = tokens.ends_like(token, start);
                    if is_end && open.block.chunks.is_empty() {
                        open.flush();
                    }
                    open.has_markup = true;
                    open.source.append(std::mem::take(&mut silent));
                    self.keep(&mut open.source, token..token + 1);
                    if is_end {
                        open.block.region.end = token + 1;
                        open.block.joins_next = carried.joins_next;
                        self.depth -= 1;
                        return Ok(open.finish(mode.optimisation));
                    }
                }
            }
        }
        self.fail(start, "the paragraph does not end")
    }

    /// Reads a string of a worksheet, which has runs in it.
    pub fn string(&mut self, start: usize, mode: Mode<'_>) -> Result<Block<'t>> {
        let tokens = self.tokens;
        let end = tokens.partner(start);
        let mut block = Block {
            namespace: tokens.namespace(start),
            region: start..end + 1,
            head: start + 1,
            ..Block::default()
        };
        let mut merger = Merger::new(mode.styles);
        let mut carried = Carried::default();
        let mut cursor = Cursor::new(start + 1..end);
        while let Some(token) = cursor.next() {
            if tokens.kind(token) != Kind::Start {
                continue;
            }
            let run = match tokens.local(token) {
                "r" => self.run(token, &mut cursor, mode, None, &mut carried)?,
                // Text without formatting is not in a run.
                "t" => {
                    cursor.skip_to(tokens.partner(token));
                    let text = characters_in(tokens, token)?;
                    let mut whole = Source::default();
                    self.keep_element(&mut whole, token);
                    (!text.is_empty()).then(|| Run {
                        namespace: tokens.namespace(token),
                        body: vec![Piece::Text(text)],
                        whole,
                        ..Run::default()
                    })
                }
                // How to pronounce the text.
                _ => {
                    cursor.skip_to(tokens.partner(token));
                    None
                }
            };
            if let Some(run) = run {
                let added = merger.add(run);
                added.map_err(|message| (tokens.span(token).start, message))?;
            }
        }
        for edge in [start, end] {
            let mut source = Source::default();
            self.keep(&mut source, edge..edge + 1);
            block.chunks.push(Chunk::Markup(source));
            if edge == start {
                block.chunks.append(&mut merger.take());
            }
        }
        Ok(block)
    }

    /// Adds a line break after a run to its text, if it is one, and part of the text.
    fn breaks_text(&self, token: usize, merger: &mut Merger<'t, '_>) -> bool {
        let Some(line_break) = self.text_of(token, false) else {
            return false;
        };
        let run = merger.current.as_mut();
        let text = run.and_then(|run| {
            run.body.iter_mut().find_map(|piece| match piece {
                Piece::Text(text) => Some(text),
                Piece::Markup(_) => None,
            })
        });
        // Okapi fails if there is a run without any.
        text.map(|text| text.to_mut().push(line_break)).is_some()
    }

    fn starts_run(&self, token: usize) -> bool {
        self.tokens.starts(token, "r") && self.tokens.namespace(token) != Namespace::MATH
    }

    fn paragraph_properties(&mut self, start: usize) -> Result<ParagraphProperties> {
        let tokens = self.tokens;
        let mut properties = ParagraphProperties::default();
        if tokens.prefix(start) == "a" {
            for attribute in tokens.attributes(start) {
                let attribute = attribute?;
                if attribute.local == "lvl" {
                    properties.style = Some(self.symbols.symbol(&attribute.value));
                    break;
                }
            }
            return Ok(properties);
        }
        properties.list = ListLevel::of(tokens, start, self.symbols)?;
        let mut token = start + 1;
        while token < tokens.partner(start) {
            if tokens.kind(token) == Kind::Start {
                let end = tokens.partner(token);
                match tokens.local(token) {
                    "pStyle"
                        if properties.style.is_none()
                            && tokens.namespace(token) == tokens.namespace(start) =>
                    {
                        let value = tokens.attribute(token, Namespace::WORD, "val")?;
                        properties.style = value.map(|value| self.symbols.symbol(&value));
                    }
                    "rPr" => {
                        let mut inner = token + 1;
                        while inner < end {
                            if tokens.is_in(inner, Kind::Start, Namespace::WORD) {
                                match tokens.local(inner) {
                                    "del" => properties.joins_next = true,
                                    // What the formatting was before a change. Okapi
                                    // looks into none of these.
                                    "rPrChange" | "ins" | "moveTo" | "moveFrom" => {
                                        inner = tokens.partner(inner);
                                    }
                                    _ => {}
                                }
                            }
                            inner += 1;
                        }
                    }
                    _ => {}
                }
                token = end;
            }
            token += 1;
        }
        Ok(properties)
    }

    /// Reads an element with runs in it. `source` is what comes before it.
    fn container(
        &mut self,
        start: usize,
        mut source: Source,
        cursor: &mut Cursor,
        mode: Mode<'_>,
        style: Option<Symbol>,
        carried: &mut Carried,
    ) -> Result<Chunk<'t>> {
        self.enter(start)?;
        let tokens = self.tokens;
        self.keep(&mut source, start..start + 1);
        let mut before_chunks = None;
        // How many deleted elements are open. What is in them is not written again.
        let mut deleted = 0;
        let mut chunks = Vec::new();
        // Like Okapi, this forgets the style of the paragraph when it joins runs.
        let mut merger = Merger::new(mode.styles);
        while let Some(token) = cursor.next() {
            if tokens.ends_like(token, start) {
                chunks.append(&mut merger.take());
                self.depth -= 1;
                self.keep(&mut source, token..token + 1);
                let (start_source, end) = match before_chunks {
                    Some(before) => (before, source),
                    None => (source, Source::default()),
                };
                return Ok(Chunk::Container(Container {
                    name: tokens.local(start),
                    namespace: tokens.namespace(start),
                    chunks,
                    start: start_source,
                    end,
                }));
            }
            if let Some(is_deleted) = self.revision(token) {
                match tokens.kind(token) {
                    Kind::Start => deleted += u32::from(is_deleted),
                    _ => deleted -= u32::from(is_deleted),
                }
                continue;
            }
            if tokens.kind(token) != Kind::Start {
                self.keep(&mut source, token..token + 1);
                continue;
            }
            match tokens.local(token) {
                "r" if self.starts_run(token) => {
                    if let Some(mut run) = self.run(token, cursor, mode, style, carried)? {
                        if deleted > 0 {
                            run.forget_sources();
                        }
                        let before = std::mem::take(&mut source);
                        match &before_chunks {
                            Some(_) => run.before = before,
                            None => before_chunks = Some(before),
                        }
                        let added = merger.add(run);
                        added.map_err(|message| (tokens.span(token).start, message))?;
                    }
                }
                "hyperlink" | "smartTag" | "sdt" => {
                    chunks.append(&mut merger.take());
                    let mut before = std::mem::take(&mut source);
                    if before_chunks.is_none() {
                        before_chunks = Some(std::mem::take(&mut before));
                    }
                    chunks.push(self.container(token, before, cursor, mode, style, carried)?);
                }
                "smartTagPr" | "sdtPr" | "sdtEndPr" => {
                    self.keep_element(&mut source, token);
                    cursor.skip_to(tokens.partner(token));
                }
                _ => self.keep(&mut source, token..token + 1),
            }
        }
        self.fail(start, "the element does not end")
    }

    /// Whether a token starts or ends a tracked change of text, and if so, whether that
    /// removed the text.
    fn revision(&self, token: usize) -> Option<bool> {
        if self.tokens.namespace(token) != Namespace::WORD {
            return None;
        }
        match self.tokens.local(token) {
            "ins" | "moveTo" => Some(false),
            "del" | "moveFrom" => Some(true),
            _ => None,
        }
    }

    /// Whether a token starts an empty element whose partner can be in another paragraph.
    /// It stays, even where the text skips it.
    fn is_marker(&self, token: usize) -> bool {
        self.tokens.is_in(token, Kind::Start, Namespace::WORD)
            && matches!(
                self.tokens.local(token),
                "bookmarkStart" | "bookmarkEnd" | "moveToRangeStart" | "moveToRangeEnd"
            )
    }

    /// Skips what tracked changes removed, and marks that nobody sees. `parent` is the name
    /// of the element that a move can go out of.
    fn skip_revision(
        &mut self,
        token: usize,
        cursor: &mut Cursor,
        ranges: &mut Ranges<'t>,
        parent: &str,
    ) -> Result<bool> {
        let tokens = self.tokens;
        if tokens.namespace(token) != Namespace::WORD {
            return Ok(false);
        }
        match (tokens.kind(token), tokens.local(token)) {
            // The text inside counts.
            (Kind::Start | Kind::End, "ins" | "moveTo") => Ok(true),
            (Kind::Start, "del" | "moveFrom" | "proofErr") => {
                cursor.skip_to(tokens.partner(token));
                Ok(true)
            }
            (Kind::Start, _) => self.skip_range(token, cursor, ranges, parent),
            _ => Ok(false),
        }
    }

    pub fn skip_range(
        &mut self,
        token: usize,
        cursor: &mut Cursor,
        ranges: &mut Ranges<'t>,
        parent: &str,
    ) -> Result<bool> {
        let tokens = self.tokens;
        if !tokens.is_in(token, Kind::Start, Namespace::WORD) {
            return Ok(false);
        }
        let id = || tokens.attribute(token, Namespace::WORD, "id");
        match tokens.local(token) {
            "bookmarkStart" => {
                let name = tokens.attribute(token, Namespace::WORD, "name")?;
                if name.as_deref() != Some(LAST_EDIT) {
                    return Ok(false);
                }
                ranges.bookmark = id()?;
            }
            "bookmarkEnd" if ranges.bookmark == id()? => ranges.bookmark = None,
            "moveToRangeStart" => ranges.moved_to = id()?,
            "moveToRangeEnd" if ranges.moved_to == id()? => ranges.moved_to = None,
            "moveFromRangeStart" => return self.skip_moved(token, cursor, ranges, parent),
            "moveFromRangeEnd" if id()?.is_none() => {
                return self.skip_moved(token, cursor, ranges, parent);
            }
            _ => return Ok(false),
        }
        cursor.skip_to(tokens.partner(token));
        Ok(true)
    }

    /// Skips all from the start of moved text to the next end of any.
    fn skip_moved(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        ranges: &mut Ranges<'t>,
        parent: &str,
    ) -> Result<bool> {
        let tokens = self.tokens;
        cursor.skip_to(tokens.partner(start));
        while let Some(token) = cursor.next() {
            let local = tokens.local(token);
            let ended = match tokens.kind(token) {
                Kind::Start => false,
                Kind::End => true,
                _ => continue,
            };
            if local == parent {
                ranges.crossed_parent = ended;
            }
            match local {
                "tr" => ranges.crossed_row = ended,
                "tbl" => ranges.crossed_table = ended,
                "moveFromRangeEnd" if !ended && tokens.namespace(token) == Namespace::WORD => {
                    cursor.skip_to(tokens.partner(token));
                    return Ok(true);
                }
                _ => {}
            }
        }
        self.fail(start, "the moved text does not end")
    }

    /// The formatting that a `<w:rPr>` stands for, or no element.
    fn format(
        &mut self,
        mode: Mode<'_>,
        paragraph_style: Option<Symbol>,
        element: Option<usize>,
    ) -> Result<Rc<Format>> {
        let (text, scope) = match element {
            Some(token) => (self.tokens.element(token), self.tokens.scope(token)),
            None => ("", 0),
        };
        let fail = |message| (self.tokens.span(element.unwrap_or(0)).start, message);
        let key = match mode.styles {
            TextStyles::None => (paragraph_style, text, scope, 0),
            TextStyles::Word(_) => (paragraph_style, text, scope, 1),
            TextStyles::Shape(style) => {
                let properties = style.of_level(paragraph_style).map_err(fail)?;
                (
                    None,
                    text,
                    scope,
                    Rc::as_ptr(&properties).cast::<()>() as usize,
                )
            }
        };
        if let Some(format) = self.formats.get(&key) {
            return Ok(Rc::clone(format));
        }
        let mut direct = match element {
            Some(token) => read_properties(self.tokens, token, self.symbols)?,
            None => Vec::new(),
        };
        let style = direct.iter().find_map(|property| match property.value {
            Value::Style(style) => Some(style),
            _ => None,
        });
        let inherited = mode
            .styles
            .inherited(paragraph_style, style)
            .map_err(fail)?;
        let is_word = element.is_some_and(|token| self.tokens.prefix(token) == "w");
        if self.config.optimise_styles || !is_word {
            minify(&mut direct, &inherited);
        }
        let vanishes = |properties: &[Property]| {
            properties.iter().find_map(|property| match property.value {
                Value::Toggle(on, _) if property.name.1 == Symbol::VANISH => Some(on),
                _ => None,
            })
        };
        let is_hidden = vanishes(&direct).or_else(|| vanishes(&inherited));
        let fonts = properties::fonts(&direct).or_else(|| properties::fonts(&inherited));
        let format = Rc::new(Format {
            direct,
            style,
            inherited,
            fonts: fonts.map(|(_, fonts)| fonts).unwrap_or_default(),
            is_hidden,
        });
        self.formats.insert(key, Rc::clone(&format));
        Ok(format)
    }

    /// Whether text with some formatting is not to be translated. `is_hidden` says that of
    /// what came before it in the run.
    fn hides(&self, format: &Format, paragraph_style: Option<Symbol>, is_hidden: bool) -> bool {
        let config = self.config;
        if config.translate_hidden {
            return false;
        }
        if format.is_hidden.unwrap_or(is_hidden) {
            return true;
        }
        let run_style = format
            .direct
            .iter()
            .find_map(|property| match property.value {
                Value::Style(style) => Some(style),
                _ => None,
            });
        let is_left_out = match paragraph_style.or(run_style) {
            Some(style) => {
                let style = self.symbols.text(style);
                config.styles.excludes(|value| value == style)
            }
            // Okapi leaves out text without a style only together with this.
            None => !config.styles.is_exclusion() && config.highlights.is_exclusion(),
        };
        if is_left_out {
            return true;
        }
        let color = |name| {
            let mut properties = format.direct.iter().chain(&*format.inherited);
            // The colors of Word have this in whichever namespace.
            let color = properties.find_map(|property| {
                let written = property.written.filter(|_| property.name.1 == name);
                Some((property.name.0, written?))
            });
            color.map(|(namespace, written)| (namespace, self.symbols.text(written)))
        };
        let is_left_out = match color(Symbol::HIGHLIGHT) {
            Some((_, color)) => {
                let is_same = |value: &str| properties::is_highlight(color, value);
                config.highlights.excludes(is_same)
            }
            None => !config.highlights.is_exclusion(),
        };
        is_left_out
            || color(Symbol::COLOR).is_some_and(|(namespace, color)| {
                let mut excluded = config.excluded_colors.iter();
                if namespace == Namespace::SPREADSHEET {
                    let color = ColorAttributes::parse(color);
                    let palette = self.palette;
                    let is_color =
                        |palette: &Palette| excluded.any(|value| palette.is_color(&color, value));
                    return palette.is_some_and(is_color);
                }
                excluded.any(|value| colors::is_text_color(color, value))
            })
    }

    /// The text that an element in a run stands for, if it is not a code.
    fn text_of(&self, token: usize, is_hidden: bool) -> Option<char> {
        let tokens = self.tokens;
        if tokens.kind(token) != Kind::Start {
            return None;
        }
        match tokens.local(token) {
            "tab" if self.config.tabs_are_text && !is_hidden => Some('\t'),
            "br" | "cr" if !is_hidden => {
                let kind = tokens.attribute(token, tokens.namespace(token), "type");
                let kind = kind.ok()?;
                let is_line = !matches!(kind.as_deref(), Some("page" | "column"));
                self.config.line_break.filter(|_| is_line)
            }
            "noBreakHyphen" if self.config.hyphens_are_text => Some('-'),
            _ => None,
        }
    }

    /// Reads a run. There is none if it is empty.
    fn run(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        mode: Mode<'_>,
        paragraph_style: Option<Symbol>,
        carried: &mut Carried,
    ) -> Result<Option<Run<'t>>> {
        let mut open = OpenRun {
            run: Run {
                namespace: self.tokens.namespace(start),
                ..Run::default()
            },
            mode,
            format: self.format(mode, paragraph_style, None)?,
            is_hidden: None,
            text: Cow::Borrowed(""),
            has_markup: false,
            source: Source::default(),
            waiting: Vec::new(),
            claim: None,
            carried: Carried::default(),
            ranges: Ranges::default(),
            fields: 0,
        };
        let mut format = None;
        while let Some(token) = cursor.next() {
            if self.tokens.ends_like(token, start) {
                open.finish(self.is_east_asian);
                let mut whole = start..token + 1;
                if let Some(claim) = open.claim.take() {
                    // Another field can begin in that run and end in one after it.
                    self.is_scattered |= self.tokens.partner(claim) != token;
                    // The end of the paragraph is between the two.
                    let end = open.carried.deferred.first().copied().unwrap_or(claim);
                    whole = claim..token + 1;
                    carried.claimed = Some(whole.clone());
                    self.keep(&mut open.run.whole, start..end);
                }
                carried.deferred.append(&mut open.carried.deferred);
                carried.joins_next |= open.carried.joins_next;
                let is_empty = open.run.body.is_empty() && open.run.nested.is_empty();
                if self.keeps_sources {
                    open.run.whole.add(whole);
                    open.run.origin = Some(Box::new(Origin {
                        run: start,
                        format,
                        fonts: None,
                    }));
                }
                return Ok((!is_empty).then_some(open.run));
            }
            let is_start = self.tokens.kind(token) == Kind::Start;
            if open.is_hidden.is_none() && !(is_start && self.tokens.local(token) == "rPr") {
                open.is_hidden = Some(self.hides(&open.format, paragraph_style, false));
            }
            if is_start {
                match self.tokens.local(token) {
                    "rPr" => {
                        open.format = self.format(mode, paragraph_style, Some(token))?;
                        let is_hidden = open.is_hidden.unwrap_or(false);
                        open.is_hidden = Some(self.hides(&open.format, paragraph_style, is_hidden));
                        format = Some(token);
                        cursor.skip_to(self.tokens.partner(token));
                        continue;
                    }
                    "p" | "rt" | "rubyBase" => {
                        self.nested_block(token, cursor, &mut open)?;
                        continue;
                    }
                    "fldChar" if self.field_mark(token)? == FieldMark::Begin => {
                        self.field(token, cursor, &mut open)?;
                        open.run.has_field = true;
                        continue;
                    }
                    _ => {}
                }
            }
            if !self.skip_in_run(token, cursor, &mut open)? {
                self.attributes(token, &mut open)?;
                self.content(token, cursor, &mut open)?;
            }
        }
        self.fail(start, "the run does not end")
    }

    fn nested_block(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        open: &mut OpenRun<'t, '_>,
    ) -> Result<()> {
        open.flush_text();
        let mode = match (self.tokens.prefix(start), self.tokens.local(start)) {
            ("a", _) => Mode {
                styles: TextStyles::None,
                optimisation: Optimisation::Always,
            },
            (_, "rt" | "rubyBase") => Mode {
                optimisation: Optimisation::None,
                ..open.mode
            },
            _ => open.mode,
        };
        let mut block = self.block(start, cursor, mode)?;
        self.keep(&mut open.source, block.region.clone());
        cursor.put_first(std::mem::take(&mut block.deferred));
        block.optimise();
        open.run.has_nested = true;
        open.has_markup = true;
        if block.has_visible_text() {
            self.nested += 1;
            open.run.nested.push(Nested {
                number: self.nested,
                content: NestedContent::Block(block),
            });
            return Ok(());
        }
        // The block becomes markup, but what is nested in it stays.
        for chunk in block.chunks {
            match chunk {
                Chunk::Markup(_) => {}
                Chunk::Run(run) => open.run.nested.extend(run.nested),
                Chunk::Container(container) => {
                    for chunk in container.chunks {
                        if let Chunk::Run(run) = chunk {
                            open.run.nested.extend(run.nested);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn skip_in_run(
        &mut self,
        token: usize,
        cursor: &mut Cursor,
        open: &mut OpenRun<'t, '_>,
    ) -> Result<bool> {
        let tokens = self.tokens;
        if tokens.kind(token) == Kind::Start {
            if tokens.namespace(token) == Namespace::WORD
                && match tokens.local(token) {
                    "lastRenderedPageBreak" => true,
                    "softHyphen" => self.config.ignore_soft_hyphens,
                    _ => false,
                }
            {
                cursor.skip_to(tokens.partner(token));
                return Ok(true);
            }
            let is_fallback = tokens.namespace(token) == Namespace::COMPATIBILITY
                && tokens.local(token) == "Fallback";
            if is_fallback || is_ignored(tokens, token) {
                self.keep_element(&mut open.source, token);
                cursor.skip_to(tokens.partner(token));
                return Ok(true);
            }
        }
        let is_skipped = self.skip_revision(token, cursor, &mut open.ranges, "r")?;
        if is_skipped && self.is_marker(token) {
            self.keep_element(&mut open.source, token);
        }
        Ok(is_skipped)
    }

    /// Takes the texts from the attributes of images and shapes.
    fn attributes(&mut self, token: usize, open: &mut OpenRun<'t, '_>) -> Result<()> {
        let tokens = self.tokens;
        if tokens.kind(token) != Kind::Start {
            return Ok(());
        }
        let config = self.config;
        let translatable = match tokens.local(token) {
            "docPr" | "cNvPr" => [
                config.translate_graphic_names.then_some("name"),
                config.translate_graphic_descriptions.then_some("descr"),
            ],
            "textpath" => [Some("string"), None],
            _ => return Ok(()),
        };
        for translatable in translatable.into_iter().flatten() {
            for attribute in tokens.attributes(token) {
                let attribute = attribute?;
                if attribute.local == translatable {
                    self.nested += 1;
                    open.run.has_nested = true;
                    open.run.nested.push(Nested {
                        number: self.nested,
                        content: NestedContent::Attribute {
                            is_name: translatable != "string",
                            text: attribute.value,
                            span: attribute.span,
                        },
                    });
                }
            }
        }
        Ok(())
    }

    /// Adds a token of a run to its text or its markup.
    fn content(
        &mut self,
        token: usize,
        cursor: &mut Cursor,
        open: &mut OpenRun<'t, '_>,
    ) -> Result<()> {
        let tokens = self.tokens;
        let is_start = tokens.kind(token) == Kind::Start;
        if let Some(text) = self.text_of(token, open.is_hidden.unwrap_or(false)) {
            open.flush_markup();
            open.text.to_mut().push(text);
            cursor.skip_to(tokens.partner(token));
            return Ok(());
        }
        match tokens.local(token) {
            "t" if is_start => {
                open.flush_markup();
                while let Some(inner) = cursor.next() {
                    if tokens.ends_like(inner, token) {
                        // A run in a drawing needs one, even without text.
                        let is_drawing = tokens.namespace(token) == Namespace::DRAWING;
                        if is_drawing && open.text.is_empty() {
                            self.keep(&mut open.source, token..inner + 1);
                        }
                        return Ok(());
                    }
                    let text = tokens.characters(inner)?;
                    match open.text.is_empty() {
                        true => open.text = text,
                        false => open.text.to_mut().push_str(&text),
                    }
                }
                self.fail(token, "the text does not end")
            }
            _ if tokens.is_blank(token) => {
                self.keep(&mut open.source, token..token + 1);
                Ok(())
            }
            local => {
                open.flush_text();
                let mut end = token;
                match local {
                    "p" => {}
                    "pPr" if is_start => {
                        let properties = self.paragraph_properties(token)?;
                        open.carried.joins_next |= properties.joins_next;
                        if open.run.body.is_empty() {
                            open.run.lists.push(properties.list());
                        }
                        end = tokens.partner(token);
                        cursor.skip_to(end);
                    }
                    _ if self.skip_in_run(token, cursor, open)? => return Ok(()),
                    _ => {}
                }
                open.has_markup = true;
                self.keep(&mut open.source, token..end + 1);
                Ok(())
            }
        }
    }

    fn field_mark(&self, token: usize) -> Result<FieldMark> {
        if !self.tokens.starts(token, "fldChar") {
            return Ok(FieldMark::None);
        }
        let mark = self
            .tokens
            .attribute(token, Namespace::WORD, "fldCharType")?;
        Ok(match mark.as_deref() {
            Some("begin") => FieldMark::Begin,
            Some("separate") => FieldMark::Separate,
            Some("end") => FieldMark::End,
            _ => FieldMark::None,
        })
    }

    /// Reads a field to its end, which can be in another paragraph. Its result is text if
    /// the field is a link, and otherwise all of it is markup.
    fn field(
        &mut self,
        start: usize,
        cursor: &mut Cursor,
        open: &mut OpenRun<'t, '_>,
    ) -> Result<()> {
        self.enter(start)?;
        let tokens = self.tokens;
        open.fields += 1;
        open.has_markup = true;
        self.keep_element(&mut open.source, start);
        cursor.skip_to(tokens.partner(start));
        let mut code = String::new();
        let mut is_link = false;
        let mut in_result = false;
        // What comes after the end of a paragraph waits: it is only part of this run if
        // the field goes on in one more paragraph.
        let mut deferred: Vec<usize> = Vec::new();
        while let Some(token) = cursor.next() {
            match self.field_mark(token)? {
                FieldMark::End => {
                    match is_link {
                        true => self.field_end(token, cursor, deferred, open)?,
                        false => {
                            open.has_markup = true;
                            self.keep_element(&mut open.source, token);
                            cursor.skip_to(tokens.partner(token));
                        }
                    }
                    open.fields -= 1;
                    self.depth -= 1;
                    return Ok(());
                }
                FieldMark::Separate => {
                    open.has_markup = true;
                    self.keep_element(&mut open.source, token);
                    cursor.skip_to(tokens.partner(token));
                    in_result = true;
                    continue;
                }
                FieldMark::Begin => {
                    if is_link {
                        self.contents(std::mem::take(&mut deferred), open)?;
                    }
                    self.field(token, cursor, open)?;
                    continue;
                }
                FieldMark::None => {}
            }
            if tokens.starts(token, "instrText") {
                let is_first = code.is_empty();
                code = self.field_code(token)?;
                if is_first {
                    is_link = self.config.translated_fields.contains(&code);
                }
                open.has_markup = true;
                self.keep_element(&mut open.source, token);
                cursor.skip_to(tokens.partner(token));
            } else if !is_link || !in_result {
                if !self.skip_in_run(token, cursor, open)? {
                    open.has_markup = true;
                    self.keep(&mut open.source, token..token + 1);
                }
            } else if tokens.ends(token, "p") {
                self.contents(std::mem::take(&mut deferred), open)?;
                deferred.push(token);
            } else if deferred.is_empty() {
                self.attributes(token, open)?;
                self.content(token, cursor, open)?;
            } else if tokens.starts(token, "pPr") {
                deferred.extend(token..=tokens.partner(token));
                cursor.skip_to(tokens.partner(token));
            } else {
                let source = std::mem::take(&mut open.source);
                if !self.skip_in_run(token, cursor, open)? {
                    deferred.push(token);
                }
                let silent = std::mem::replace(&mut open.source, source);
                open.waiting.extend(silent.ranges());
            }
        }
        self.depth -= 1;
        Ok(())
    }

    /// The first word of an `<w:instrText>`.
    fn field_code(&self, start: usize) -> Result<String> {
        for token in start..self.tokens.partner(start) {
            let text = self.tokens.characters(token)?;
            let text = text.trim_matches(|c| c <= ' ');
            if !text.is_empty() {
                let end = text.find(' ').unwrap_or(text.len());
                return Ok(text[..end].to_owned());
            }
        }
        Ok(String::new())
    }

    fn field_end(
        &mut self,
        end: usize,
        cursor: &mut Cursor,
        mut deferred: Vec<usize>,
        open: &mut OpenRun<'t, '_>,
    ) -> Result<()> {
        let tokens = self.tokens;
        if deferred.iter().any(|&token| tokens.ends(token, "r")) {
            self.contents(deferred, open)?;
            open.has_markup = true;
            self.keep_element(&mut open.source, end);
            cursor.skip_to(tokens.partner(end));
            return Ok(());
        }
        // The end is in the first run of a paragraph. That run stays with the field.
        let run = deferred.iter().rposition(|&token| self.starts_run(token));
        let run = deferred.split_off(run.unwrap_or(0));
        let claim = run.first().copied().filter(|_| open.fields == 1);
        // Two of them, and a paragraph between.
        self.is_scattered |= claim.is_some() && open.claim.is_some();
        open.claim = claim.or(open.claim);
        self.contents(run, open)?;
        open.has_markup = true;
        self.keep_element(&mut open.source, end);
        cursor.skip_to(tokens.partner(end));
        if open.fields == 1 {
            open.carried.deferred.append(&mut deferred);
            return Ok(());
        }
        while let Some(token) = cursor.next() {
            // This one is not read as a field, so what it takes is in no order.
            self.is_scattered |= self.field_mark(token)? == FieldMark::Begin;
            self.attributes(token, open)?;
            self.content(token, cursor, open)?;
            if tokens.ends(token, "r") {
                break;
            }
        }
        self.contents(deferred, open)
    }

    fn contents(&mut self, deferred: Vec<usize>, open: &mut OpenRun<'t, '_>) -> Result<()> {
        let mut waiting = std::mem::take(&mut open.waiting).into_iter().peekable();
        let mut cursor = Cursor::over(deferred);
        while let Some(token) = cursor.next() {
            while let Some(silent) = waiting.next_if(|silent| silent.start < token) {
                open.source.add(silent);
            }
            self.attributes(token, open)?;
            self.content(token, &mut cursor, open)?;
        }
        waiting.for_each(|silent| open.source.add(silent));
        Ok(())
    }
}

/// The text in an element.
pub(crate) fn characters_in<'t>(tokens: &Tokens<'t>, start: usize) -> Result<Cow<'t, str>> {
    let mut all = Cow::Borrowed("");
    for token in start + 1..tokens.partner(start) {
        let text = tokens.characters(token)?;
        match all.is_empty() {
            true => all = text,
            false => all.to_mut().push_str(&text),
        }
    }
    Ok(all)
}

impl Ranges<'_> {
    fn crossed(&self) -> Option<Moved> {
        self.crossed_parent.then_some(match self {
            _ if self.crossed_table => Moved::Table,
            _ if self.crossed_row => Moved::Row,
            _ => Moved::Paragraph,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldMark {
    None,
    Begin,
    Separate,
    End,
}
