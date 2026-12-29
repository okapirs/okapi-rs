//! Reads the parts with styled text: the main one, headers, footers, notes, comments,
//! charts and diagrams.

use std::cell::Cell;

use okapi_core::{CodeFinder, ResourceId, TextFragment, TextUnit};

use crate::block::{Block, Chunk, Moved, Optimisation};
use crate::chart_caches;
use crate::codes::protect;
use crate::config::WordConfig;
use crate::numbering::UsedLevels;
use crate::palette::Palette;
use crate::parser::{Mode, Parser, Ranges, TextStyles};
use crate::slide_styles::{STYLES, ShapeOptions, Shapes};
use crate::strings::{has_plain_text, has_runs, plain_unit};
use crate::styles::Styles;
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Cursor, Kind, Tokens};
use crate::units::{PlacedUnit, UnitPlace, units_of};
use crate::xml::XmlError;

/// The tags of a table since the last paragraph. If all paragraphs of a row or table turn
/// out to be deleted, so is that.
#[derive(Default)]
struct Pending {
    /// For each piece of markup, whether other tokens can join it.
    pieces: Vec<bool>,
    /// The piece and the token of each start and end of a row, and those of tables.
    rows: Vec<(usize, usize)>,
    tables: Vec<(usize, usize)>,
}

impl Pending {
    fn add(&mut self) {
        self.pieces.push(false);
    }

    fn add_row(&mut self, token: usize) {
        self.rows.push((self.pieces.len(), token));
        self.add();
    }

    fn add_table(&mut self, token: usize) {
        self.tables.push((self.pieces.len(), token));
        self.add();
    }

    fn add_other(&mut self) {
        if self.pieces.last() != Some(&true) {
            self.pieces.push(true);
        }
    }

    fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    fn clear(&mut self) {
        self.remove_from(0);
    }

    fn remove_from(&mut self, piece: usize) {
        self.pieces.truncate(piece);
        for places in [&mut self.rows, &mut self.tables] {
            while places.last().is_some_and(|&(place, _)| place >= piece) {
                places.pop();
            }
        }
    }

    /// The last of the places, not counting the last piece of all.
    fn last_of(&self, places: &[(usize, usize)]) -> Option<(usize, usize)> {
        let is_last = |&&(piece, _): &&(usize, usize)| piece + 1 == self.pieces.len();
        places.iter().rev().find(|place| !is_last(place)).copied()
    }
}

/// A paragraph with those before it whose ends are deleted.
struct Joined<'t> {
    block: Block<'t>,
    /// Where the first and the last of the paragraphs start.
    first: usize,
    last: usize,
    /// Whether text was moved from or to a place inside of them.
    is_crossed: bool,
}

/// Counts what Okapi puts between units, for the identifiers of some of them.
struct DocumentParts {
    number: u32,
    has_markup: bool,
}

impl DocumentParts {
    fn end(&mut self) {
        self.number += u32::from(std::mem::take(&mut self.has_markup));
    }
}

/// How to read a part.
#[derive(Clone, Copy)]
pub(crate) struct Options<'o> {
    /// What the identifiers of the text units start with.
    pub id: &'o str,
    /// Nothing for documents without styles of text.
    pub styles: Option<&'o Styles>,
    /// The name of the elements with text, which is `p` nearly everywhere.
    pub paragraph: &'static str,
    pub config: &'o WordConfig,
    pub is_east_asian: bool,
    /// Whether to note how each unit is written.
    pub is_merge: bool,
    pub finder: Option<&'o CodeFinder>,
    /// The colors of an Excel document.
    pub palette: Option<&'o Palette>,
    /// Where to note the lists that paragraphs belong to.
    pub lists: Option<&'o UsedLevels>,
    pub kind: PartKind<'o>,
    /// The path of the workbook that a chart has its data from.
    pub workbook: &'o str,
}

/// What decides about the formatting that a paragraph gives to its text.
#[derive(Clone, Copy)]
pub(crate) enum PartKind<'o> {
    Other,
    /// A chart or diagram in a presentation.
    Drawing,
    /// A slide, or a part like one.
    Slide(ShapeOptions<'o>),
}

/// Units that belong together, one first and those nested in it after it, with the names
/// of fonts and such in them.
pub(crate) type Sink<'s> = &'s mut dyn FnMut(Vec<PlacedUnit<'_>>, &Symbols);

/// Calls `sink` with the text units of a part.
pub(crate) fn read(
    tokens: &Tokens<'_>,
    symbols: &mut Symbols,
    options: Options<'_>,
    sink: Sink<'_>,
) -> Result<(), XmlError> {
    let Options { id, styles, .. } = options;
    let root = (0..tokens.len()).find(|&token| tokens.kind(token) == Kind::Start);
    let declares = |prefix| root.is_some_and(|root| tokens.declares(root, prefix));
    let in_drawing = match declares("a") {
        true => Optimisation::Always,
        false => Optimisation::None,
    };
    let mode = Mode {
        styles: styles.map_or(TextStyles::None, TextStyles::Word),
        optimisation: match options.kind {
            PartKind::Drawing => in_drawing,
            PartKind::Other if options.config.optimise_styles && declares("w") => {
                Optimisation::WithoutStyles
            }
            _ => Optimisation::None,
        },
    };
    let mut shapes = match options.kind {
        PartKind::Slide(options) => Some(Shapes::new(options)),
        _ => None,
    };
    let mut parser = Parser::new(
        tokens,
        symbols,
        options.config,
        options.is_east_asian,
        options.is_merge,
    );
    parser.palette = options.palette;
    let number = Cell::new(0);
    // Says whether there were any units.
    let emit = |joined: Joined<'_>, is_skipped: bool, symbols: &Symbols, sink: Sink<'_>| {
        let Joined {
            mut block,
            first,
            last,
            is_crossed,
        } = joined;
        if let Some((used, styles)) = options.lists.zip(styles) {
            let runs = block.content().iter().filter_map(|chunk| match chunk {
                Chunk::Run(run) => Some(&run.lists),
                _ => None,
            });
            let lists = runs.flatten().chain([&block.list]);
            used.borrow_mut()
                .extend(lists.map(|list| styles.list_of(list)));
        }
        block.optimise();
        if block.content().is_empty() {
            return false;
        }
        number.set(number.get() + 1);
        let span = tokens.span(first).start..tokens.span(tokens.partner(last)).end;
        let mut units = Vec::new();
        let id = format!("{id}-tu{}", number.get());
        units_of(block, &id, &span, 0, false, options.finder, &mut units);
        if units.is_empty() || is_skipped {
            return false;
        }
        for placed in units.iter_mut().filter(|_| is_crossed) {
            if let UnitPlace::Paragraph(plan) = &mut placed.place {
                placed.place = UnitPlace::Scattered(std::mem::take(plan));
            }
        }
        sink(units, symbols);
        true
    };

    let mut cursor = Cursor::new(0..tokens.len());
    let mut pending = Pending::default();
    let mut ranges = Ranges::default();
    let mut parts = DocumentParts {
        number: 0,
        has_markup: true,
    };
    let mut in_picture = false;
    let mut before: Option<Joined<'_>> = None;
    // The number of comments without runs.
    let mut plain = 0;
    while let Some(token) = cursor.next() {
        if let Some(shapes) = &mut shapes {
            shapes.visit(tokens, token)?;
        }
        let is_start = match tokens.kind(token) {
            Kind::Start => true,
            Kind::End => false,
            _ => {
                match pending.is_empty() {
                    true => parts.has_markup = true,
                    false => pending.add_other(),
                }
                continue;
            }
        };
        let is_word = tokens.namespace(token) == Namespace::WORD;
        let is_skipped = shapes.as_ref().is_some_and(Shapes::skips);
        match tokens.local(token) {
            name if is_start && name == options.paragraph => {
                let is_plain = options.paragraph == "text" && has_plain_text(tokens, token);
                if is_plain && !has_runs(tokens, token) {
                    // Okapi does not see these, so they have identifiers of their own.
                    cursor.skip_to(tokens.partner(token));
                    let id = format!("{id}-text{}", plain + 1);
                    if let Some(unit) = plain_unit(tokens, token, &id, options.finder)? {
                        plain += 1;
                        sink(vec![unit], parser.symbols());
                    }
                    continue;
                }
                let style = shapes.as_ref().map(|shapes| &shapes.style);
                let mode = match style {
                    Some(Some(style)) => Mode {
                        styles: TextStyles::Shape(style),
                        optimisation: in_drawing,
                    },
                    _ => mode,
                };
                let mut block = match is_plain {
                    true => {
                        cursor.skip_to(tokens.partner(token));
                        parser.string(token, mode)?
                    }
                    false => parser.paragraph(token, &mut cursor, mode)?,
                };
                let mut is_crossed = parser.is_crossed;
                if let Some(moved) = block.moved {
                    let place = match moved {
                        Moved::Paragraph => None,
                        Moved::Row => pending.last_of(&pending.rows),
                        Moved::Table => pending.last_of(&pending.tables),
                    };
                    if let Some((piece, _)) = place {
                        pending.remove_from(piece);
                    }
                    continue;
                }
                parts.has_markup |= !pending.is_empty();
                parts.end();
                pending.clear();
                cursor.put_back(std::mem::take(&mut block.deferred));
                let mut first = token;
                if let Some(before) = before.take() {
                    first = before.first;
                    is_crossed |= before.is_crossed;
                    block.join(before.block, tokens);
                }
                let joins_next = block.joins_next;
                let joined = Joined {
                    block,
                    first,
                    last: token,
                    is_crossed,
                };
                match joins_next {
                    true => before = Some(joined),
                    false => {
                        parts.has_markup |= !emit(joined, is_skipped, parser.symbols(), sink);
                    }
                }
            }
            "tbl" if is_start => pending.add_table(token),
            "tr" if is_start => pending.add_row(token),
            "tblGrid" | "txBody" if is_start => pending.add(),
            "tblGrid" => pending.add(),
            "tblPr" | "bodyPr" if is_start => {
                pending.add();
                cursor.skip_to(tokens.partner(token));
            }
            "txBody" if !pending.is_empty() => pending.add(),
            "tr" if !pending.is_empty() => pending.add_row(token),
            "tbl" => match pending.last_of(&pending.tables) {
                Some((piece, _)) => pending.remove_from(piece),
                None => {
                    pending.clear();
                    parts.has_markup = true;
                }
            },
            name if is_start && STYLES.contains(&name) => {
                match pending.is_empty() {
                    true => parts.has_markup = true,
                    false => pending.add(),
                }
                cursor.skip_to(tokens.partner(token));
            }
            "nvPicPr" => {
                in_picture = is_start;
                parts.has_markup = true;
            }
            // Pictures are in runs, unless the document is broken.
            "docPr" | "cNvPr" if is_start && in_picture && !is_skipped => {
                parts.end();
                parts.number += 1;
                let attributes = tokens.attributes(token).collect::<Result<Vec<_>, _>>()?;
                // In a slide, the shapes know that.
                let is_hidden = shapes.is_none()
                    && tokens.prefix(token) == "p"
                    && attributes
                        .iter()
                        .any(|a| a.local == "hidden" && matches!(&*a.value, "1" | "true" | "on"));
                let mut names = 0;
                for attribute in attributes.into_iter().filter(|_| !is_hidden) {
                    let is_wanted = match attribute.local {
                        "name" => options.config.translate_picture_names,
                        "descr" => options.config.translate_picture_descriptions,
                        _ => false,
                    };
                    if is_wanted && !attribute.value.chars().all(is_whitespace) {
                        names += 1;
                        let id = format!("{id}-dp{}-sub{names}", parts.number);
                        let text = TextFragment::plain(attribute.value);
                        let protected = options.finder.and_then(|finder| protect(finder, &text));
                        let text = protected.map_or(text, |(text, _)| text);
                        let unit = TextUnit::new(ResourceId::named(id), text, tokens.span(token));
                        let place = UnitPlace::Attribute {
                            span: attribute.span,
                            is_name: attribute.local == "name",
                        };
                        sink(
                            vec![PlacedUnit {
                                unit,
                                place,
                                depth: 0,
                            }],
                            parser.symbols(),
                        );
                    }
                }
            }
            "strCache" | "numCache"
                if is_start
                    && match tokens.local(token) {
                        "strCache" => options.config.translate_chart_strings,
                        _ => options.config.translate_chart_numbers,
                    } =>
            {
                cursor.skip_to(tokens.partner(token));
                let ids = (id, number.get());
                let units = chart_caches::read(tokens, token, ids, options.workbook)?;
                number.set(number.get() + units.len() as u32);
                parts.end();
                // There is markup before each of them, and after the last one.
                parts.number += units.len() as u32 + 1;
                for unit in units {
                    sink(vec![unit], parser.symbols());
                }
            }
            "sectPrChange" | "tblGridChange" | "tblPrExChange" | "trPrChange" | "tcPrChange"
            | "ins"
                if is_start && is_word =>
            {
                cursor.skip_to(tokens.partner(token));
            }
            "del" if is_start && is_word => {
                if let Some((piece, row)) = pending.last_of(&pending.rows) {
                    skip_row(tokens, row, &mut cursor)?;
                    pending.remove_from(piece);
                }
            }
            _ if parser.skip_range(token, &mut cursor, &mut ranges, "")? => {}
            "moveToRangeEnd" if is_start && is_word => cursor.skip_to(tokens.partner(token)),
            _ if !pending.is_empty() => pending.add_other(),
            _ => parts.has_markup = true,
        }
    }
    if let Some(joined) = before {
        emit(joined, false, parser.symbols(), sink);
    }
    Ok(())
}

/// Like Java's method for it, which leaves out spaces that do not break.
pub(crate) fn is_whitespace(character: char) -> bool {
    match character {
        '\u{1C}'..='\u{1F}' => true,
        '\u{85}' | '\u{A0}' | '\u{2007}' | '\u{202F}' => false,
        _ => character.is_whitespace(),
    }
}

/// Goes on after the end of the row.
fn skip_row(tokens: &Tokens<'_>, row: usize, cursor: &mut Cursor) -> Result<(), XmlError> {
    let mut depth = 0;
    while let Some(token) = cursor.next() {
        if tokens.local(token) != "tr" || tokens.namespace(token) != tokens.namespace(row) {
            continue;
        }
        match (tokens.kind(token), depth) {
            (Kind::Start, _) => depth += 1,
            (_, 0) => return Ok(()),
            _ => depth -= 1,
        }
    }
    Err((tokens.span(row).start, "the row does not end".to_owned()))
}
