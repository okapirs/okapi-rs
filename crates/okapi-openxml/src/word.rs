//! Word documents.

use std::cell::RefCell;
use std::collections::HashSet;

use okapi_core::{CodeFinder, Edits, FilterError, MergeReport, Translations, language_tag};

use crate::config::WordConfig;
use crate::document::{PartEvent, edited, malformed, part_id};
use crate::document_properties;
use crate::links;
use crate::locale::Locale;
use crate::merge::PartMerge;
use crate::numbering::{self, ListLevel};
use crate::package::{DocumentKind, Package, PackageError, Part, relationships_part};
use crate::part;
use crate::styles::Styles;
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Kind, Tokens};
use crate::units::PlacedUnit;
use crate::xml::XmlError;

/// Okapi's filter for Word documents (`okf_openxml`).
#[derive(Debug, Clone)]
pub struct WordFilter {
    config: WordConfig,
    code_finder: Option<CodeFinder>,
    is_east_asian: bool,
}

/// What to do with the parts of a content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Styled,
    Glossary,
    Settings,
    Properties,
    Numbering,
    Links,
}

const STYLES: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
const SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";

/// Nothing if `config` leaves out such parts.
fn kind_of(content_type: &str, config: &WordConfig) -> Option<PartKind> {
    let office = "application/vnd.openxmlformats-officedocument.";
    if content_type == "application/vnd.ms-word.document.macroEnabled.main+xml" {
        return Some(PartKind::Styled);
    }
    if content_type == "application/vnd.openxmlformats-package.core-properties+xml" {
        return config.translate_properties.then_some(PartKind::Properties);
    }
    if content_type == "application/vnd.openxmlformats-package.relationships+xml" {
        return config.translate_link_addresses.then_some(PartKind::Links);
    }
    match content_type.strip_prefix(office)? {
        "wordprocessingml.document.main+xml"
        | "wordprocessingml.endnotes+xml"
        | "wordprocessingml.footnotes+xml"
        | "drawingml.diagramData+xml"
        | "drawingml.chart+xml" => Some(PartKind::Styled),
        "wordprocessingml.header+xml" | "wordprocessingml.footer+xml" => config
            .translate_headers_and_footers
            .then_some(PartKind::Styled),
        "wordprocessingml.comments+xml" => config.translate_comments.then_some(PartKind::Styled),
        "wordprocessingml.document.glossary+xml" => Some(PartKind::Glossary),
        "wordprocessingml.settings+xml" => Some(PartKind::Settings),
        "wordprocessingml.numbering+xml" => {
            config.translate_numbering.then_some(PartKind::Numbering)
        }
        _ => None,
    }
}

impl WordFilter {
    /// What Okapi writes for the type of a document of these.
    pub const MIME_TYPE: &str = "undefined";

    /// `source_language` decides about some quotation marks, which have East Asian fonts
    /// in some languages.
    pub fn new(source_language: &str) -> Self {
        let east_asian = [
            "ii-CN", "ja-JP", "ko-KR", "zh-CN", "zh-HK", "zh-MO", "zh-SG", "zh-TW",
        ];
        Self {
            config: WordConfig::default(),
            code_finder: None,
            is_east_asian: east_asian.contains(&&*language_tag(source_language)),
        }
    }

    /// The error is one in the rules for codes.
    pub fn with_config(source_language: &str, config: WordConfig) -> Result<Self, FilterError> {
        let finder = CodeFinder::new(&config.code_finder_rules)?;
        Ok(Self {
            config,
            code_finder: Some(finder).filter(|finder| !finder.is_empty()),
            ..Self::new(source_language)
        })
    }

    /// Calls `sink` with the parts of a document and the text units in them.
    ///
    /// The `span` of a unit is that of its paragraph in the XML of the part. Text units can
    /// be nested in others, such as those of a text box, and have the same `span` then. The
    /// identifier of a nested one is that of the outer one with `-sub` and a number.
    ///
    /// Of a template (`.dotx`), only headers, footers, notes and such are extracted, as in
    /// Okapi. There can be none, and no part at all.
    pub fn extract(
        &self,
        package: &Package<'_>,
        sink: &mut dyn FnMut(PartEvent<'_>),
    ) -> Result<(), PackageError> {
        self.for_each_part(package, &mut |name, reading, symbols| {
            sink(PartEvent::StartPart(name));
            let Some((part, reading)) = reading else {
                return Ok(());
            };
            let text = &part.text;
            let result = match reading {
                Reading::Properties => document_properties::extract(text, symbols, &mut |unit| {
                    sink(PartEvent::TextUnit(unit));
                }),
                reading => Tokens::new(text, symbols).and_then(|tokens| {
                    reading.units(&tokens, symbols, &mut |units, _| {
                        for placed in units {
                            sink(PartEvent::TextUnit(placed.unit));
                        }
                    })
                }),
            };
            result.map_err(|error| malformed(name, text, error))
        })
    }

    /// Returns the document with the targets of `translations`, and what happened to them.
    ///
    /// Only paragraphs whose translation differs from the source are written again. In
    /// those, tracked changes are accepted. If `translations` name two languages, the language
    /// and the direction of the text change to those of the target. Everything else keeps its
    /// bytes.
    pub fn merge(
        &self,
        package: &Package<'_>,
        translations: &Translations,
    ) -> Result<(Vec<u8>, MergeReport), PackageError> {
        let mut report = MergeReport::default();
        let locale = Locale::of(translations);
        let locale = locale.as_ref();
        let mut changed: Vec<(String, Vec<u8>)> = Vec::new();
        self.for_each_part(package, &mut |name, reading, symbols| {
            let Some((part, reading)) = reading else {
                return Ok(());
            };
            let text = &part.text;
            let fail = |error| malformed(name, text, error);
            let mut merge = PartMerge::new(
                (name, text),
                translations,
                locale,
                &self.config,
                &mut report,
            );
            match reading {
                Reading::Properties => {
                    document_properties::extract(text, symbols, &mut |unit| {
                        merge.property(text, &unit);
                    })
                    .map_err(fail)?;
                }
                mut reading => {
                    let tokens = Tokens::new(text, symbols).map_err(fail)?;
                    if let Reading::Styled(options) = &mut reading {
                        merge.start(&tokens, None).map_err(fail)?;
                        options.is_merge = true;
                    }
                    let mut result = Ok(());
                    let read = reading.units(&tokens, symbols, &mut |mut units, symbols| {
                        if result.is_ok() {
                            result = merge.units(&tokens, symbols, &mut units);
                        }
                    });
                    read.and(result).map_err(fail)?;
                }
            }
            let edits = merge.edits;
            changed.extend(edited(name, part, edits)?);
            Ok(())
        })?;
        for name in package.parts().filter(|_| locale.is_some()) {
            let content_type = package.content_type(name);
            let is_styles = [STYLES, SETTINGS].contains(&content_type) && name.ends_with(".xml");
            let Some(locale) = locale.filter(|_| is_styles) else {
                continue;
            };
            let part = package.read(name)?;
            let mut edits = Edits::new(&part.text);
            Tokens::new(&part.text, &mut Symbols::default())
                .and_then(|tokens| locale.change_styles(&tokens, &mut edits))
                .map_err(|error| malformed(name, &part.text, error))?;
            changed.extend(edited(name, part, edits)?);
        }
        let changed = changed.iter().map(|(name, part)| (&**name, &**part));
        let document = package.replace(&changed.collect::<Vec<_>>())?;
        Ok((document, report))
    }

    /// Calls `read` with each part that belongs to the texts of a document, and how to read
    /// it if there can be any in it.
    fn for_each_part(&self, package: &Package<'_>, read: ReadPart<'_>) -> Result<(), PackageError> {
        if package.kind() != DocumentKind::Word {
            let content_type = package.content_type(package.main_part());
            return Err(PackageError::UnknownKind(content_type.to_owned()));
        }
        let mut symbols = Symbols::default();
        let main = package.main_part();
        let styles = read_styles(package, main, &mut symbols)?;
        // Okapi finds the styles of the glossary by way of the main part only.
        let relationships = package.relationships(main)?;
        let glossary = relationships
            .of_type(package.namespace(), "/glossaryDocument")
            .next()
            .map(|glossary| glossary.target.as_str());
        let mut glossary_styles = None;

        // The texts of lists come last, when it is known which of them there are.
        let numbering = relationships.of_type(package.namespace(), "/numbering");
        let numbering = numbering.map(|part| part.target.as_str()).next();
        let used_lists = RefCell::default();
        let finder = self.code_finder.as_ref();

        let links = relationships_part(main);
        let first = ["_rels/.rels", links.as_str(), main];
        let names: Vec<&str> = package.parts().collect();
        let is_there = |name: &&str| names.contains(name);
        let last = numbering.filter(|name| is_there(name) && !first.contains(name));
        let others = names.iter().copied();
        let others = others.filter(|name| !first.contains(name) && Some(*name) != last);
        let first = first.into_iter().filter(is_there);
        for name in first.chain(others).chain(last) {
            let kind = kind_of(package.content_type(name), &self.config);
            let is_xml = name.ends_with(".xml") || name.ends_with(".rels");
            let Some(kind) = kind.filter(|_| is_xml) else {
                continue;
            };
            let id = &part_id(name);
            match kind {
                PartKind::Settings => {
                    read(name, None, &mut symbols)?;
                    continue;
                }
                PartKind::Properties => {
                    let part = package.read(name)?;
                    read(name, Some((part, Reading::Properties)), &mut symbols)?;
                    continue;
                }
                PartKind::Links => {
                    let part = package.read(name)?;
                    let tokens = Tokens::new(&part.text, &mut symbols);
                    let has_links = tokens.and_then(|tokens| links::has_external(&tokens));
                    if has_links.map_err(|error| malformed(name, &part.text, error))? {
                        let namespace = package.namespace();
                        let reading = Reading::Links { id, namespace };
                        read(name, Some((part, reading)), &mut symbols)?;
                    }
                    continue;
                }
                PartKind::Numbering if Some(name) != last => continue,
                PartKind::Numbering => {
                    let part = package.read(name)?;
                    let used = &used_lists.borrow();
                    let reading = Reading::Numbering { id, used, finder };
                    read(name, Some((part, reading)), &mut symbols)?;
                    continue;
                }
                PartKind::Styled | PartKind::Glossary => {}
            }
            let part = package.read(name)?;
            let styles = match (kind, &mut glossary_styles) {
                (PartKind::Glossary, Some(styles)) => styles,
                (PartKind::Glossary, none) => none.insert(match glossary {
                    Some(glossary) => read_styles(package, glossary, &mut symbols)?,
                    None => Styles::default(),
                }),
                _ => &styles,
            };
            let options = part::Options {
                id,
                styles: Some(styles),
                paragraph: "p",
                config: &self.config,
                is_east_asian: self.is_east_asian,
                is_merge: false,
                finder,
                palette: None,
                lists: self.config.translate_numbering.then_some(&used_lists),
                kind: part::PartKind::Other,
                workbook: "",
            };
            read(name, Some((part, Reading::Styled(options))), &mut symbols)?;
        }
        Ok(())
    }
}

/// Gets the path of a part, and how to read it if there can be texts in it.
type ReadPart<'r> =
    &'r mut dyn FnMut(&str, Option<(Part, Reading<'_>)>, &mut Symbols) -> Result<(), PackageError>;

/// How to find the texts in a part.
enum Reading<'o> {
    Properties,
    Styled(part::Options<'o>),
    /// The part with the lists that paragraphs belong to.
    Numbering {
        id: &'o str,
        used: &'o HashSet<ListLevel>,
        finder: Option<&'o CodeFinder>,
    },
    /// The addresses of links.
    Links {
        id: &'o str,
        /// The namespace of the relationship types.
        namespace: &'o str,
    },
}

impl Reading<'_> {
    /// Calls `sink` with the units in `tokens`. Properties are read in another way.
    fn units(
        self,
        tokens: &Tokens<'_>,
        symbols: &mut Symbols,
        sink: part::Sink<'_>,
    ) -> Result<(), XmlError> {
        match self {
            Reading::Properties => Ok(()),
            Reading::Styled(options) => {
                if !options.config.accept_revisions {
                    refuse_revisions(tokens)?;
                }
                part::read(tokens, symbols, options, sink)
            }
            Reading::Numbering { id, used, finder } => {
                let mut one = |unit: PlacedUnit<'_>| sink(vec![unit], symbols);
                numbering::extract(tokens, symbols, id, used, finder, &mut one)
            }
            Reading::Links { id, namespace } => {
                let mut one = |unit: PlacedUnit<'_>| sink(vec![unit], symbols);
                links::extract(tokens, namespace, id, &mut one)
            }
        }
    }
}

/// Fails if there are tracked changes.
fn refuse_revisions(tokens: &Tokens<'_>) -> Result<(), XmlError> {
    let revision = (0..tokens.len()).find(|&token| {
        let local = tokens.local(token);
        tokens.is_in(token, Kind::Start, Namespace::WORD)
            && (matches!(local, "ins" | "del" | "moveTo" | "moveFrom")
                || local.starts_with("moveToRange")
                || local.starts_with("moveFromRange")
                || local.ends_with("PrChange")
                || matches!(local, "tblGridChange" | "tblPrExChange"))
    });
    match revision {
        Some(token) => {
            let message = "the document has tracked changes, which the options do not accept";
            Err((tokens.span(token).start, message.to_owned()))
        }
        None => Ok(()),
    }
}

/// The styles for a part, none if it does not refer to any.
fn read_styles(
    package: &Package<'_>,
    part: &str,
    symbols: &mut Symbols,
) -> Result<Styles, PackageError> {
    let relationships = package.relationships(part)?;
    let mut styles = relationships.of_type(package.namespace(), "/styles");
    let Some(styles) = styles.next() else {
        return Ok(Styles::default());
    };
    let text = package.read(&styles.target)?.text;
    Styles::read(&text, symbols).map_err(|error| malformed(&styles.target, &text, error))
}
