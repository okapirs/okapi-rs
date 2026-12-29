//! PowerPoint documents.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use okapi_core::{CodeFinder, FilterError, MergeReport, TextUnit, Translations};

use crate::document::{PartEvent, edited, malformed, part_id};
use crate::document_properties;
use crate::links;
use crate::locale::Locale;
use crate::merge::PartMerge;
use crate::package::{DocumentKind, Package, PackageError, Part, relationships_part};
use crate::part;
use crate::powerpoint_config::{PartOrder, PowerPointConfig};
use crate::slide_styles::{ListStyle, ShapeOptions, SlideStyles};
use crate::symbols::Symbols;
use crate::tokens::{Kind, Tokens};
use crate::xml::{attribute_at, root_at};

/// The namespace of the relationships of the document itself.
const PACKAGE_RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// What slides and such have other parts for.
const RELATED: [&str; 7] = [
    "/slideLayout",
    "/slideMaster",
    "/notesSlide",
    "/notesMaster",
    "/comments",
    "/chart",
    "/diagramData",
];

/// Okapi's filter for PowerPoint documents (`okf_openxml`).
#[derive(Debug, Clone, Default)]
pub struct PowerPointFilter {
    config: PowerPointConfig,
    code_finder: Option<CodeFinder>,
}

/// What to do with the parts of a content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Slide,
    Layout,
    Master,
    Notes,
    NotesMaster,
    Comments,
    Chart,
    Diagram,
    Properties,
    Links,
}

impl PartKind {
    fn of(content_type: &str) -> Option<Self> {
        let kind = match content_type.strip_prefix("application/vnd.openxmlformats-") {
            Some("package.core-properties+xml") => return Some(Self::Properties),
            Some("package.relationships+xml") => return Some(Self::Links),
            kind => kind?.strip_prefix("officedocument.")?,
        };
        Some(match kind {
            "presentationml.slide+xml" => Self::Slide,
            "presentationml.slideLayout+xml" => Self::Layout,
            "presentationml.slideMaster+xml" => Self::Master,
            "presentationml.notesSlide+xml" => Self::Notes,
            "presentationml.notesMaster+xml" => Self::NotesMaster,
            "presentationml.comments+xml" => Self::Comments,
            "drawingml.chart+xml" => Self::Chart,
            "drawingml.diagramData+xml" => Self::Diagram,
            _ => return None,
        })
    }
}

/// Whether nothing is translated in a part because of the slides that have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Use {
    /// Whether the options name none of them.
    is_excluded: bool,
    /// Whether all of them are hidden.
    is_hidden: bool,
}

impl Use {
    fn is_left_out(self) -> bool {
        self.is_excluded || self.is_hidden
    }
}

/// The slides of a document and the parts that belong to them.
#[derive(Debug, Default)]
struct Presentation {
    /// In the order they are shown.
    slides: Vec<String>,
    masters: Vec<String>,
    notes_masters: Vec<String>,
    /// The parts that others refer to, with what the relationship is for.
    related: HashMap<String, Vec<(&'static str, String)>>,
    /// All of these.
    listed: HashMap<String, PartKind>,
    /// The slides and all parts that they have, also those of their layouts and notes.
    uses: HashMap<String, Use>,
    /// The masters and layouts that have charts and diagrams, by the path of those.
    owners: HashMap<String, (PartKind, String)>,
    /// The style for all text.
    defaults: ListStyle,
}

/// The parts in the order of their texts.
#[derive(Debug, Default)]
struct Names {
    /// Some can be there more than once.
    list: Vec<String>,
    /// Those that are in the list with their charts and diagrams.
    with_drawings: HashSet<String>,
}

impl Presentation {
    fn read(
        package: &Package<'_>,
        config: &PowerPointConfig,
        symbols: &mut Symbols,
    ) -> Result<Self, PackageError> {
        let mut presentation = Self::default();
        presentation.read_lists(package, symbols)?;
        let named: Option<HashSet<usize>> = config
            .slides
            .as_ref()
            .map(|slides| slides.iter().map(|&number| number as usize).collect());
        for (number, slide) in presentation.slides.clone().into_iter().enumerate() {
            let is_named = |named: &HashSet<usize>| named.contains(&(number + 1));
            let state = Use {
                is_excluded: !named.as_ref().is_none_or(is_named),
                is_hidden: !config.translate_hidden && is_hidden(package, &slide)?,
            };
            presentation.uses.insert(slide, state);
        }
        let slides = presentation.slides.clone();
        let layouts = presentation.add_uses(package, &slides, "/slideLayout")?;
        presentation.add_uses(package, &layouts, "/slideMaster")?;
        let notes = presentation.add_uses(package, &slides, "/notesSlide")?;
        presentation.add_uses(package, &notes, "/notesMaster")?;
        for kind in ["/comments", "/chart", "/diagramData"] {
            presentation.add_uses(package, &slides, kind)?;
        }
        for (kind, owners) in [
            (PartKind::Master, presentation.masters.clone()),
            (PartKind::Layout, layouts),
        ] {
            for owner in owners {
                for part in ["/chart", "/diagramData"] {
                    for part in presentation.related(package, &owner, part)? {
                        let owner = (kind, owner.clone());
                        presentation.owners.entry(part).or_insert(owner);
                    }
                }
            }
        }
        Ok(presentation)
    }

    /// Finds the slides and masters.
    fn read_lists(
        &mut self,
        package: &Package<'_>,
        symbols: &mut Symbols,
    ) -> Result<(), PackageError> {
        let main = package.main_part();
        let text = package.read(main)?.text;
        let fail = |error| malformed(main, &text, error);
        let tokens = Tokens::new(&text, symbols).map_err(fail)?;
        let namespace = symbols.namespace(package.namespace());
        let parts = package.relationships(main)?;
        let parts: HashMap<&str, &str> = parts
            .iter()
            .map(|part| (part.id.as_str(), part.target.as_str()))
            .collect();
        // The extensions at the end have others with these names.
        let mut own = (0..tokens.len()).filter(|&token| tokens.kind(token) == Kind::Start);
        let root = own.next().map(|root| tokens.namespace(root));
        for token in own.filter(|&token| Some(tokens.namespace(token)) == root) {
            let (list, kind) = match tokens.local(token) {
                "defaultTextStyle" => {
                    self.defaults = ListStyle::read(&tokens, token, symbols).map_err(fail)?;
                    continue;
                }
                "sldId" => (&mut self.slides, PartKind::Slide),
                "sldMasterId" => (&mut self.masters, PartKind::Master),
                "notesMasterId" => (&mut self.notes_masters, PartKind::NotesMaster),
                _ => continue,
            };
            let id = tokens.attribute(token, namespace, "id").map_err(fail)?;
            let part = id.and_then(|id| parts.get(&*id)).ok_or_else(|| {
                let message = "the presentation has no part for this".to_owned();
                fail((tokens.span(token).start, message))
            })?;
            if !self.listed.contains_key(*part) {
                self.listed.insert((*part).to_owned(), kind);
                list.push((*part).to_owned());
            }
        }
        Ok(())
    }

    /// The parts of a kind that another one refers to.
    fn related(
        &mut self,
        package: &Package<'_>,
        part: &str,
        kind: &str,
    ) -> Result<Vec<String>, PackageError> {
        if !self.related.contains_key(part) {
            let relationships = package.relationships(part)?;
            let mut known = HashSet::new();
            let mut related = Vec::new();
            for kind in RELATED {
                for part in relationships.of_type(package.namespace(), kind) {
                    if known.insert((kind, &part.target)) {
                        related.push((kind, part.target.clone()));
                    }
                }
            }
            self.related.insert(part.to_owned(), related);
        }
        let related = self.related[part].iter();
        let related = related.filter(|(known, _)| *known == kind);
        Ok(related.map(|(_, part)| part.clone()).collect())
    }

    /// Notes that the parts of a kind that `owners` refer to belong to the same slides, and
    /// returns them, each once.
    fn add_uses(
        &mut self,
        package: &Package<'_>,
        owners: &[String],
        kind: &str,
    ) -> Result<Vec<String>, PackageError> {
        let mut added = Vec::new();
        for owner in owners {
            let state = self.uses[owner];
            for part in self.related(package, owner, kind)? {
                match self.uses.get_mut(&part) {
                    Some(known) => {
                        known.is_excluded &= state.is_excluded;
                        known.is_hidden &= state.is_hidden;
                    }
                    None => {
                        self.uses.insert(part.clone(), state);
                        added.push(part);
                    }
                }
            }
        }
        Ok(added)
    }

    /// Whether the texts of a part are translated. All parts of a kind can be left out by
    /// `config`, and some because of their slides.
    fn is_translated(
        &self,
        package: &Package<'_>,
        config: &PowerPointConfig,
        kind: PartKind,
        part: &str,
    ) -> bool {
        let state = self.uses.get(part);
        if state.is_some_and(|state| state.is_left_out()) {
            return false;
        }
        let is_listed = || self.listed.get(part) == Some(&kind);
        let is_of_owner = || {
            let owner = self.owners.get(part).filter(|_| config.translate_masters);
            match owner {
                Some((kind, owner)) => self.is_translated(package, config, *kind, owner),
                None => state.is_some(),
            }
        };
        match kind {
            PartKind::Slide => is_listed(),
            PartKind::Layout => config.translate_masters && state.is_some(),
            PartKind::Master => config.translate_masters && is_listed(),
            PartKind::Notes => config.translate_notes && state.is_some(),
            PartKind::NotesMaster => {
                let is_wanted = config.translate_notes && config.translate_masters;
                is_wanted && is_listed()
            }
            PartKind::Comments => config.common.translate_comments,
            PartKind::Properties => config.common.translate_properties,
            PartKind::Chart => config.translate_charts && is_of_owner(),
            PartKind::Diagram => config.translate_diagrams && is_of_owner(),
            PartKind::Links => {
                let owner = owner_of_relationships(part);
                let kind = PartKind::of(package.content_type(&owner));
                let kind = kind.filter(|kind| *kind != PartKind::Links);
                config.common.translate_link_addresses
                    && kind.is_some_and(|kind| self.is_translated(package, config, kind, &owner))
            }
        }
    }

    /// The parts in the order of their texts.
    fn order(
        &mut self,
        package: &Package<'_>,
        order: PartOrder,
    ) -> Result<Vec<String>, PackageError> {
        let mut names = Names::default();
        if order.properties {
            let relationships = package.relationships("")?;
            let kind = "/metadata/core-properties";
            let properties = relationships.of_type(PACKAGE_RELATIONSHIPS, kind);
            names
                .list
                .extend(properties.map(|part| part.target.clone()));
        }
        for master in self.masters.clone() {
            self.add_with_drawings(package, order, &master, &mut names)?;
            let mut layouts = self.related(package, &master, "/slideLayout")?;
            layouts.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
            for layout in layouts {
                self.add_with_drawings(package, order, &layout, &mut names)?;
            }
        }
        for master in &self.notes_masters {
            names.list.push(master.clone());
            let links = order.links.then(|| relationships_part(master));
            names.list.extend(links);
        }
        for slide in self.slides.clone() {
            self.add_with_drawings(package, order, &slide, &mut names)?;
            for (is_wanted, kind) in [(order.notes, "/notesSlide"), (order.comments, "/comments")] {
                if is_wanted {
                    names.list.extend(self.related(package, &slide, kind)?);
                }
            }
        }
        let parts: HashSet<&str> = package.parts().collect();
        let mut known = HashSet::new();
        let mut names = names.list;
        names.retain(|name| parts.contains(&**name) && known.insert(name.clone()));
        names.extend(
            package
                .parts()
                .filter(|&name| !known.contains(name))
                .map(str::to_owned),
        );
        Ok(names)
    }

    fn add_with_drawings(
        &mut self,
        package: &Package<'_>,
        order: PartOrder,
        part: &str,
        names: &mut Names,
    ) -> Result<(), PackageError> {
        // Many masters can share their layouts.
        if !names.with_drawings.insert(part.to_owned()) {
            return Ok(());
        }
        let names = &mut names.list;
        names.push(part.to_owned());
        names.extend(order.links.then(|| relationships_part(part)));
        if order.diagrams {
            names.extend(self.related(package, part, "/diagramData")?);
        }
        if order.charts {
            for chart in self.related(package, part, "/chart")? {
                let links = order.links.then(|| relationships_part(&chart));
                names.push(chart);
                names.extend(links);
            }
        }
        Ok(())
    }

    /// The path of the layout of a slide, or the master of a layout or of notes.
    fn base_of(
        &mut self,
        package: &Package<'_>,
        kind: PartKind,
        part: &str,
    ) -> Result<Option<(PartKind, String)>, PackageError> {
        let (relationship, base) = match kind {
            PartKind::Slide => ("/slideLayout", PartKind::Layout),
            PartKind::Layout => ("/slideMaster", PartKind::Master),
            PartKind::Notes => ("/notesMaster", PartKind::NotesMaster),
            _ => return Ok(None),
        };
        let name = self
            .related(package, part, relationship)?
            .into_iter()
            .next();
        let is_known = |name: &String| self.listed.get(name) == Some(&base);
        let name = name.filter(|name| base == PartKind::Layout || is_known(name));
        Ok(name.map(|name| (base, name)))
    }
}

/// The part that a `.rels` file is for.
fn owner_of_relationships(part: &str) -> String {
    let name = part.strip_suffix(".rels").unwrap_or(part);
    match name.rsplit_once("_rels/") {
        Some((directory, name)) => format!("{directory}{name}"),
        None => String::new(),
    }
}

/// Whether a slide is not shown.
fn is_hidden(package: &Package<'_>, slide: &str) -> Result<bool, PackageError> {
    let text = package.read(slide)?.text;
    let show = root_at(&text).and_then(|root| attribute_at(&text, root, "show"));
    let show = show.map_err(|error| malformed(slide, &text, error))?;
    Ok(show.is_some_and(|(_, show)| !matches!(&*show, "1" | "true" | "on")))
}

/// How to find the texts in a part.
enum Reading<'o> {
    Properties,
    Comments,
    Styled(part::Options<'o>),
    /// The addresses of links.
    Links(&'o str),
}

/// Gets the path of a part and how to read it, if there can be any texts in it.
type ReadPart<'r> =
    &'r mut dyn FnMut(&str, Part, Reading<'_>, &mut Symbols) -> Result<(), PackageError>;

impl PowerPointFilter {
    /// The error is one in the rules for codes.
    pub fn with_config(config: PowerPointConfig) -> Result<Self, FilterError> {
        let finder = CodeFinder::new(&config.common.code_finder_rules)?;
        Ok(Self {
            config,
            code_finder: Some(finder).filter(|finder| !finder.is_empty()),
        })
    }

    /// Calls `sink` with the parts of a document and the text units in them.
    ///
    /// The texts of masters and layouts come first, then those of the slides in their order. The
    /// rest follows, such as notes and comments, as it is in the file.
    pub fn extract(
        &self,
        package: &Package<'_>,
        sink: &mut dyn FnMut(PartEvent<'_>),
    ) -> Result<(), PackageError> {
        self.for_each_part(package, false, &mut |name, part, reading, symbols| {
            sink(PartEvent::StartPart(name));
            let text = &part.text;
            let mut one = |unit: TextUnit<'_>| sink(PartEvent::TextUnit(unit));
            let result = match reading {
                Reading::Properties => document_properties::extract(text, symbols, &mut one),
                Reading::Comments => document_properties::extract_comments(text, symbols, &mut one),
                Reading::Styled(options) => Tokens::new(text, symbols).and_then(|tokens| {
                    part::read(&tokens, symbols, options, &mut |units, _| {
                        for placed in units {
                            one(placed.unit);
                        }
                    })
                }),
                Reading::Links(id) => Tokens::new(text, symbols).and_then(|tokens| {
                    let namespace = package.namespace();
                    links::extract(&tokens, namespace, id, &mut |placed| one(placed.unit))
                }),
            };
            result.map_err(|error| malformed(name, text, error))
        })
    }

    /// The document with its translations. Everything else keeps its bytes.
    pub fn merge(
        &self,
        package: &Package<'_>,
        translations: &Translations,
    ) -> Result<(Vec<u8>, MergeReport), PackageError> {
        let mut report = MergeReport::default();
        let locale = Locale::of(translations);
        let locale = locale.as_ref();
        let config = &self.config.common;
        let mut changed: Vec<(String, Vec<u8>)> = Vec::new();
        self.for_each_part(package, true, &mut |name, part, reading, symbols| {
            let text = &part.text;
            let fail = |error| malformed(name, text, error);
            let mut merge = PartMerge::new((name, text), translations, locale, config, &mut report);
            let mut properties = |unit: TextUnit<'_>| merge.property(text, &unit);
            match reading {
                Reading::Properties => {
                    document_properties::extract(text, symbols, &mut properties).map_err(fail)?;
                }
                Reading::Comments => {
                    let read = document_properties::extract_comments;
                    read(text, symbols, &mut properties).map_err(fail)?;
                }
                Reading::Styled(options) => {
                    let tokens = Tokens::new(text, symbols).map_err(fail)?;
                    let shapes = match options.kind {
                        part::PartKind::Slide(shapes) => Some(shapes),
                        _ => None,
                    };
                    merge.start(&tokens, shapes).map_err(fail)?;
                    let mut result = Ok(());
                    let read = part::read(&tokens, symbols, options, &mut |mut units, symbols| {
                        if result.is_ok() {
                            result = merge.units(&tokens, symbols, &mut units);
                        }
                    });
                    read.and(result).map_err(fail)?;
                }
                Reading::Links(id) => {
                    let tokens = Tokens::new(text, symbols).map_err(fail)?;
                    let mut result = Ok(());
                    let namespace = package.namespace();
                    let read = links::extract(&tokens, namespace, id, &mut |placed| {
                        if result.is_ok() {
                            result = merge.units(&tokens, &Symbols::default(), &mut [placed]);
                        }
                    });
                    read.and(result).map_err(fail)?;
                }
            }
            let edits = merge.edits;
            changed.extend(edited(name, part, edits)?);
            Ok(())
        })?;
        let changed = changed.iter().map(|(name, part)| (&**name, &**part));
        let document = package.replace(&changed.collect::<Vec<_>>())?;
        Ok((document, report))
    }

    /// Calls `read` with each part that belongs to the texts of a document.
    fn for_each_part(
        &self,
        package: &Package<'_>,
        is_merge: bool,
        read: ReadPart<'_>,
    ) -> Result<(), PackageError> {
        if package.kind() != DocumentKind::PowerPoint {
            let content_type = package.content_type(package.main_part());
            return Err(PackageError::UnknownKind(content_type.to_owned()));
        }
        let config = &self.config;
        let mut symbols = Symbols::default();
        let mut presentation = Presentation::read(package, config, &mut symbols)?;
        let mut styles = HashMap::new();
        for name in presentation.order(package, config.order)? {
            let kind = PartKind::of(package.content_type(&name));
            let is_xml = name.ends_with(".xml") || name.ends_with(".rels");
            let Some(kind) = kind.filter(|_| is_xml) else {
                continue;
            };
            if !presentation.is_translated(package, config, kind, &name) {
                continue;
            }
            let id = &part_id(&name);
            let slide_styles;
            let part = package.read(&name)?;
            let mut workbook = String::new();
            if kind == PartKind::Chart
                && (config.common.translate_chart_strings || config.common.translate_chart_numbers)
            {
                workbook = workbook_of(package, &name, &part.text, &mut symbols)?;
            }
            let options = |kind| part::Options {
                id,
                styles: None,
                paragraph: "p",
                config: &config.common,
                is_east_asian: false,
                is_merge,
                finder: self.code_finder.as_ref(),
                palette: None,
                lists: None,
                kind,
                workbook: &workbook,
            };
            let reading = match kind {
                PartKind::Properties => Reading::Properties,
                PartKind::Comments => Reading::Comments,
                PartKind::Links => {
                    let tokens = Tokens::new(&part.text, &mut symbols);
                    let has_links = tokens.and_then(|tokens| links::has_external(&tokens));
                    if !has_links.map_err(|error| malformed(&name, &part.text, error))? {
                        continue;
                    }
                    Reading::Links(id)
                }
                PartKind::Chart | PartKind::Diagram => {
                    Reading::Styled(options(part::PartKind::Drawing))
                }
                PartKind::Slide
                | PartKind::Layout
                | PartKind::Master
                | PartKind::Notes
                | PartKind::NotesMaster => {
                    let is_slide = matches!(kind, PartKind::Slide | PartKind::Notes);
                    slide_styles = read_styles(
                        package,
                        &mut presentation,
                        (kind, &name, Some(&part.text)),
                        &mut styles,
                        &mut symbols,
                    )?;
                    Reading::Styled(options(part::PartKind::Slide(ShapeOptions {
                        styles: &slide_styles,
                        defaults: &presentation.defaults,
                        skips_hidden: !config.translate_hidden,
                        skips_placeholders: config.ignore_placeholders && !is_slide,
                    })))
                }
            };
            read(&name, part, reading, &mut symbols)?;
        }
        Ok(())
    }
}

/// The path of the workbook with the data of a chart, or nothing if there is none.
fn workbook_of(
    package: &Package<'_>,
    chart: &str,
    text: &str,
    symbols: &mut Symbols,
) -> Result<String, PackageError> {
    let fail = |error| malformed(chart, text, error);
    let tokens = Tokens::new(text, symbols).map_err(fail)?;
    let namespace = symbols.namespace(package.namespace());
    let mut all = (0..tokens.len()).filter(|&token| tokens.kind(token) == Kind::Start);
    let Some(data) = all.find(|&token| tokens.local(token) == "externalData") else {
        return Ok(String::new());
    };
    let Some(id) = tokens.attribute(data, namespace, "id").map_err(fail)? else {
        return Ok(String::new());
    };
    let relationships = package.relationships(chart)?;
    let mut parts = relationships.iter();
    let workbook = parts.find(|part| part.id == *id);
    Ok(workbook.map_or(String::new(), |part| part.target.clone()))
}

/// The styles of a slide or a part like one, whose XML can be known. `known` keeps those that others are based on.
fn read_styles(
    package: &Package<'_>,
    presentation: &mut Presentation,
    (kind, part, text): (PartKind, &str, Option<&str>),
    known: &mut HashMap<String, Rc<SlideStyles>>,
    symbols: &mut Symbols,
) -> Result<Rc<SlideStyles>, PackageError> {
    if let Some(styles) = known.get(part) {
        return Ok(Rc::clone(styles));
    }
    let base = match presentation.base_of(package, kind, part)? {
        Some((kind, base)) => {
            let base = read_styles(package, presentation, (kind, &base, None), known, symbols)?;
            Some(base)
        }
        None => None,
    };
    let read;
    let text = match text {
        Some(text) => text,
        None => {
            read = package.read(part)?.text;
            &read
        }
    };
    let styles = Tokens::new(text, symbols)
        .and_then(|tokens| SlideStyles::read(&tokens, symbols, base))
        .map_err(|error| malformed(part, text, error))?;
    let styles = Rc::new(styles);
    if !matches!(kind, PartKind::Slide | PartKind::Notes) {
        known.insert(part.to_owned(), Rc::clone(&styles));
    }
    Ok(styles)
}
