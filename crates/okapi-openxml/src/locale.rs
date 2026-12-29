//! Changes the language and the text direction of a document to those of a translation.
//!
//! Only what is needed changes. A document from right to left has a mark at every paragraph
//! and table, and at every text that was translated.

use okapi_core::{Edits, Translations, is_right_to_left, language_tag, same_language};

use crate::slide_styles::{Alignment, ShapeOptions, Shapes, Side, is_true};
use crate::symbols::Namespace;
use crate::tokens::{Kind, Tokens, children};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// Bold, italics and size have a second form, which counts for complex scripts.
const SCRIPT_PAIRS: [(&str, &str); 3] = [("b", "bCs"), ("i", "iCs"), ("sz", "szCs")];

/// What the schema wants after the direction, in the formatting of text, ...
const AFTER_RTL: &[&str] = &[
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
    "rPrChange",
];

/// ... of paragraphs ...
const AFTER_BIDI: &[&str] = &[
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

/// ... and of tables.
const AFTER_BIDI_VISUAL: &[&str] = &[
    "tblStyleRowBandSize",
    "tblStyleColBandSize",
    "tblW",
    "jc",
    "tblCellSpacing",
    "tblInd",
    "tblBorders",
    "shd",
    "tblLayout",
    "tblCellMar",
    "tblLook",
    "tblCaption",
    "tblDescription",
    "tblPrChange",
];

/// Which attribute of `<w:lang>` counts for a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Simple,
    EastAsian,
    Complex,
}

impl Script {
    fn of(language: &str) -> Self {
        // Those that Word counts as complex, apart from the ones from right to left.
        const COMPLEX: &[&str] = &[
            "as", "bn", "bo", "dz", "gu", "hi", "km", "kn", "kok", "lo", "mai", "ml", "mr", "my",
            "ne", "or", "pa", "sa", "si", "ta", "te", "th",
        ];
        let is = |known: &&str| same_language(known, language);
        if is_right_to_left(language) || COMPLEX.iter().any(is) {
            Self::Complex
        } else if ["ja", "ko", "zh", "yue", "ii"].iter().any(is) {
            Self::EastAsian
        } else {
            Self::Simple
        }
    }

    fn attribute(self) -> &'static str {
        match self {
            Self::Simple => "val",
            Self::EastAsian => "eastAsia",
            Self::Complex => "bidi",
        }
    }
}

/// From which language to which.
#[derive(Debug)]
pub(crate) struct Locale {
    source: String,
    target: String,
    script: Script,
    /// Whether the text goes from right to left now, if that changes.
    right_to_left: Option<bool>,
    /// Whether the script is complex now, if that changes.
    complex: Option<bool>,
}

/// Changes to the properties of something.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// What comes before a token.
    pub added: Vec<(usize, String)>,
    /// The starts of elements that go.
    pub removed: Vec<usize>,
}

impl Changes {
    fn add(&mut self, token: usize, xml: String) {
        match self.added.iter_mut().find(|(other, _)| *other == token) {
            Some((_, before)) => before.push_str(&xml),
            None => self.added.push((token, xml)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    pub fn before(&self, token: usize) -> Option<&str> {
        let mut added = self.added.iter();
        added
            .find(|(other, _)| *other == token)
            .map(|(_, xml)| &**xml)
    }

    /// Applies them to the element that starts at `parent`.
    fn apply(self, tokens: &Tokens<'_>, parent: usize, edits: &mut Edits) {
        let text = tokens.text();
        for token in self.removed {
            let element = tokens.span(token).start..tokens.span(tokens.partner(token)).end;
            edits.replace(text, element, false, |_| {});
        }
        for (token, xml) in self.added {
            let place = tokens.span(token);
            if token == tokens.partner(parent) && place.is_empty() {
                let name = tokens.full_name(parent);
                let tag = tokens.span(parent);
                edits.replace(text, tag.clone(), false, |output| {
                    output.push_span(tag.start..tag.end - "/>".len());
                    output.push_str(&format!(">{xml}</{name}>"));
                });
                continue;
            }
            edits.replace(text, place.start..place.start, false, |output| {
                output.push_str(&xml);
            });
        }
    }
}

impl Locale {
    /// What changes, or nothing if the languages are the same or not known.
    pub fn of(translations: &Translations) -> Option<Self> {
        let source = language_tag(translations.source_language.as_deref()?);
        let target = language_tag(translations.target_language.as_deref()?);
        let is_tag = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if source == target || target.is_empty() || !target.chars().all(is_tag) {
            return None;
        }
        let change = |before: bool, now: bool| (before != now).then_some(now);
        let script = Script::of(&target);
        let was_complex = Script::of(&source) == Script::Complex;
        Some(Self {
            right_to_left: change(is_right_to_left(&source), is_right_to_left(&target)),
            complex: change(was_complex, script == Script::Complex),
            source,
            target,
            script,
        })
    }

    /// Whether the text goes from right to left now, if that changes.
    pub fn right_to_left(&self) -> Option<bool> {
        self.right_to_left
    }

    /// Whether the formatting of a translated text can change.
    pub fn changes_runs(&self) -> bool {
        self.right_to_left.is_some() || self.complex.is_some()
    }

    /// Changes a part with texts, except for the formatting of the texts. `shapes` are those
    /// of a slide.
    pub fn change_part(
        &self,
        tokens: &Tokens<'_>,
        shapes: Option<ShapeOptions<'_>>,
        edits: &mut Edits,
    ) -> Result<()> {
        let shapes = shapes.filter(|_| self.right_to_left.is_some());
        let mut shapes = shapes.map(Shapes::new);
        for token in 0..tokens.len() {
            if let Some(shapes) = &mut shapes {
                shapes.visit(tokens, token)?;
            }
            if tokens.kind(token) != Kind::Start {
                continue;
            }
            self.change_language(tokens, token, edits)?;
            let Some(right_to_left) = self.right_to_left else {
                continue;
            };
            if (tokens.local(token), tokens.namespace(token)) == ("bodyPr", Namespace::DRAWING) {
                change_columns(tokens, token, right_to_left, edits)?;
                continue;
            }
            let (properties, element, after) = match (tokens.local(token), tokens.namespace(token))
            {
                ("p", Namespace::WORD) => ("pPr", "bidi", AFTER_BIDI),
                ("tbl", Namespace::WORD) => ("tblPr", "bidiVisual", AFTER_BIDI_VISUAL),
                ("p", Namespace::DRAWING) => {
                    change_drawing(tokens, token, right_to_left, shapes.as_ref(), edits)?;
                    continue;
                }
                ("tbl", Namespace::DRAWING) => {
                    change_table(tokens, token, right_to_left, edits)?;
                    continue;
                }
                _ => continue,
            };
            let prefix = tokens.prefix_with_colon(token);
            // Bookmarks can come before them.
            let found = children(tokens, token).find(|&child| tokens.starts(child, properties));
            if let Some(found) = found {
                let mut changes = Changes::default();
                set_mark(tokens, found, element, after, right_to_left, &mut changes)?;
                changes.apply(tokens, found, edits);
            } else if right_to_left {
                let mark = format!("<{prefix}{element}/>");
                let properties = format!("{prefix}{properties}");
                add_to_tag(
                    tokens,
                    token,
                    edits,
                    &format!("<{properties}>{mark}</{properties}>"),
                );
            }
        }
        Ok(())
    }

    /// Changes the styles, or the settings.
    pub fn change_styles(&self, tokens: &Tokens<'_>, edits: &mut Edits) -> Result<()> {
        for token in 0..tokens.len() {
            if tokens.kind(token) != Kind::Start {
                continue;
            }
            self.change_language(tokens, token, edits)?;
            if tokens.namespace(token) != Namespace::WORD {
                continue;
            }
            let mut changes = Changes::default();
            match tokens.local(token) {
                "rPr" => self.pair_scripts(tokens, token, &mut changes),
                // Paragraphs and texts have marks of their own for the other direction.
                "rtl" | "bidi" | "bidiVisual" if self.right_to_left == Some(false) => {
                    changes.removed.push(token);
                }
                _ => continue,
            }
            changes.apply(tokens, token, edits);
        }
        Ok(())
    }

    /// The changes to the formatting of a translated text.
    pub fn change_run(&self, tokens: &Tokens<'_>, format: usize) -> Result<Changes> {
        let mut changes = Changes::default();
        if tokens.namespace(format) != Namespace::WORD {
            return Ok(changes);
        }
        self.pair_scripts(tokens, format, &mut changes);
        if let Some(right_to_left) = self.right_to_left {
            set_mark(
                tokens,
                format,
                "rtl",
                AFTER_RTL,
                right_to_left,
                &mut changes,
            )?;
        }
        Ok(changes)
    }

    /// The direction of a translated text that had no formatting.
    pub fn new_mark(&self, prefix: &str) -> Option<String> {
        let is_marked = self.right_to_left == Some(true);
        is_marked.then(|| format!("<{prefix}rtl/>"))
    }

    /// Adds the bold, italics and size for the new kind of script where only those for the
    /// old one are there.
    fn pair_scripts(&self, tokens: &Tokens<'_>, format: usize, changes: &mut Changes) {
        let Some(complex) = self.complex else {
            return;
        };
        for (simple_name, complex_name) in SCRIPT_PAIRS {
            let find = |name| children(tokens, format).find(|&child| tokens.starts(child, name));
            let (there, missing, name) = match (find(simple_name), find(complex_name)) {
                (Some(there), None) if complex => (there, tokens.partner(there) + 1, complex_name),
                (None, Some(there)) if !complex => (there, there, simple_name),
                _ => continue,
            };
            let tag = &tokens.text()[tokens.span(there)];
            let attributes = &tag[1 + tokens.full_name(there).len()..tag.len() - 1];
            let attributes = attributes.trim_end_matches('/').trim_end();
            let prefix = tokens.prefix_with_colon(there);
            changes.add(missing, format!("<{prefix}{name}{attributes}/>"));
        }
    }

    /// Changes the attributes that name the language of the source. That for the script of
    /// the target names it in any case, as the text in this script is the translation. Only
    /// for Latin and such, another language can be meant, unless the source had an attribute
    /// of its own. That stays, as no text of the translation needs it.
    fn change_language(&self, tokens: &Tokens<'_>, token: usize, edits: &mut Edits) -> Result<()> {
        let namespace = tokens.namespace(token);
        let is_language = match namespace {
            Namespace::WORD => matches!(tokens.local(token), "lang" | "themeFontLang"),
            Namespace::DRAWING => matches!(tokens.local(token), "rPr" | "endParaRPr" | "defRPr"),
            _ => false,
        };
        if !is_language {
            return Ok(());
        }
        let wanted = self.script.attribute();
        let own = Script::of(&self.source).attribute();
        let mut has_wanted = false;
        let mut source_prefix = None;
        let mut names_own = false;
        let mut named = Vec::new();
        for attribute in tokens.attributes(token) {
            let attribute = attribute?;
            let is_word = namespace == Namespace::WORD;
            let (is_known, is_wanted) = match namespace {
                Namespace::WORD => (
                    attribute.namespace == namespace
                        && matches!(attribute.local, "val" | "eastAsia" | "bidi"),
                    attribute.local == wanted,
                ),
                _ => (
                    attribute.namespace == Namespace::NONE && attribute.local == "lang",
                    true,
                ),
            };
            if !is_known {
                continue;
            }
            has_wanted |= is_wanted;
            let is_source = same_language(&attribute.value, &self.source);
            if is_source {
                source_prefix = Some(attribute.prefix);
                names_own |= is_word && attribute.local == own;
            }
            let stays = attribute.local == own && own != "val";
            if is_wanted || (is_source && !stays) {
                let is_certain = is_source || (is_word && wanted != "val");
                named.push((attribute, is_certain));
            }
        }
        for (attribute, is_certain) in named {
            if (is_certain || names_own) && attribute.value != self.target {
                edits.replace(tokens.text(), attribute.span, false, |output| {
                    output.push_str(&self.target);
                });
            }
        }
        if let Some(prefix) = source_prefix.filter(|_| !has_wanted) {
            let at = tokens.span(token).start + 1 + tokens.full_name(token).len();
            edits.replace(tokens.text(), at..at, false, |output| {
                output.push_str(&format!(" {prefix}:{wanted}=\"{}\"", self.target));
            });
        }
        Ok(())
    }
}

/// Adds something after a tag. This is a change of the tag, since what comes after it can
/// change as well.
fn add_to_tag(tokens: &Tokens<'_>, token: usize, edits: &mut Edits, xml: &str) {
    let tag = tokens.span(token);
    let is_empty = tokens.span(tokens.partner(token)).is_empty();
    edits.replace(tokens.text(), tag.clone(), false, |output| {
        if !is_empty {
            output.push_span(tag);
            return output.push_str(xml);
        }
        output.push_span(tag.start..tag.end - "/>".len());
        output.push_str(&format!(">{xml}</{}>", tokens.full_name(token)));
    });
}

/// Adds or removes an element for the direction in the properties at `parent`.
fn set_mark(
    tokens: &Tokens<'_>,
    parent: usize,
    name: &str,
    after: &[&str],
    right_to_left: bool,
    changes: &mut Changes,
) -> Result<()> {
    let mut is_marked = false;
    for mark in children(tokens, parent).filter(|&child| tokens.starts(child, name)) {
        let value = tokens.attribute(mark, tokens.namespace(mark), "val")?;
        let is_on = !matches!(value.as_deref(), Some("0" | "false" | "off"));
        match is_on == right_to_left {
            true => is_marked = true,
            false => changes.removed.push(mark),
        }
    }
    if right_to_left && !is_marked {
        let next = children(tokens, parent).find(|&child| after.contains(&tokens.local(child)));
        let next = next.unwrap_or(tokens.partner(parent));
        let prefix = tokens.prefix_with_colon(parent);
        changes.add(next, format!("<{prefix}{name}/>"));
    }
    Ok(())
}

/// Changes the direction of a paragraph in a slide, a chart or a diagram. Its alignment names a
/// side of the page, unlike that of paragraphs in Word. On a slide, it can be that of a style, so
/// that the paragraph needs one of its own now.
fn change_drawing(
    tokens: &Tokens<'_>,
    paragraph: usize,
    right_to_left: bool,
    shapes: Option<&Shapes<'_>>,
    edits: &mut Edits,
) -> Result<()> {
    let properties = children(tokens, paragraph).find(|&child| tokens.starts(child, "pPr"));
    let mut side = Side::default();
    let mut level = 0;
    if let Some(properties) = properties {
        side = Side::read(tokens, properties)?;
        let number = tokens.attribute(properties, Namespace::NONE, "lvl")?;
        level = number.and_then(|level| level.parse().ok()).unwrap_or(0);
    }
    let has_direction = side.right_to_left.is_some();
    if let Some(shapes) = shapes {
        side = side.or(shapes.side_of(level));
        side.alignment.get_or_insert(Alignment::Left);
    }
    if side.right_to_left.unwrap_or(false) == right_to_left {
        return Ok(());
    }
    let mut wanted = Vec::new();
    match side.alignment {
        Some(Alignment::Left) => wanted.push(("algn", "r")),
        Some(Alignment::Right) => wanted.push(("algn", "l")),
        _ => {}
    }
    if right_to_left || has_direction || shapes.is_some() {
        wanted.push(("rtl", if right_to_left { "1" } else { "0" }));
    }
    let Some(properties) = properties else {
        let prefix = tokens.prefix_with_colon(paragraph);
        let attributes = wanted.iter();
        let attributes = attributes.map(|(name, value)| format!(" {name}=\"{value}\""));
        let attributes = attributes.collect::<String>();
        let properties = format!("<{prefix}pPr{attributes}/>");
        add_to_tag(tokens, paragraph, edits, &properties);
        return Ok(());
    };
    set_attributes(tokens, properties, &wanted, edits)
}

/// Changes on which side the first column of a table is.
fn change_table(
    tokens: &Tokens<'_>,
    table: usize,
    right_to_left: bool,
    edits: &mut Edits,
) -> Result<()> {
    let properties = children(tokens, table).find(|&child| tokens.starts(child, "tblPr"));
    let Some(properties) = properties else {
        if right_to_left {
            let prefix = tokens.prefix_with_colon(table);
            add_to_tag(tokens, table, edits, &format!("<{prefix}tblPr rtl=\"1\"/>"));
        }
        return Ok(());
    };
    let is_marked = Side::read(tokens, properties)?.right_to_left == Some(true);
    if is_marked == right_to_left {
        return Ok(());
    }
    let value = if right_to_left { "1" } else { "0" };
    set_attributes(tokens, properties, &[("rtl", value)], edits)
}

/// Changes where the first column of a text is, if it has more than one.
fn change_columns(
    tokens: &Tokens<'_>,
    properties: usize,
    right_to_left: bool,
    edits: &mut Edits,
) -> Result<()> {
    let attribute = |name| tokens.attribute(properties, Namespace::NONE, name);
    let count = attribute("numCol")?;
    let is_marked = attribute("rtlCol")?.is_some_and(|value| is_true(&value));
    if is_marked == right_to_left || count.is_none_or(|count| count == "1") {
        return Ok(());
    }
    let value = if right_to_left { "1" } else { "0" };
    set_attributes(tokens, properties, &[("rtlCol", value)], edits)
}

/// Changes attributes of a tag, or adds them.
fn set_attributes(
    tokens: &Tokens<'_>,
    token: usize,
    wanted: &[(&str, &str)],
    edits: &mut Edits,
) -> Result<()> {
    let mut missing = wanted.to_vec();
    for attribute in tokens.attributes(token) {
        let attribute = attribute?;
        if attribute.namespace != Namespace::NONE {
            continue;
        }
        let found = missing
            .iter()
            .position(|(name, _)| *name == attribute.local);
        if let Some(found) = found {
            let (_, value) = missing.remove(found);
            edits.replace(tokens.text(), attribute.span, false, |output| {
                output.push_str(value);
            });
        }
    }
    if !missing.is_empty() {
        let place = tokens.span(token).start + 1 + tokens.full_name(token).len();
        edits.replace(tokens.text(), place..place, false, |output| {
            for (name, value) in missing {
                output.push_str(&format!(" {name}=\"{value}\""));
            }
        });
    }
    Ok(())
}
