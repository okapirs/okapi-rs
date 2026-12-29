//! The formatting of text: what a `<w:rPr>` says, and what is the same.

use std::borrow::Cow;
use std::fmt::Write;

use quick_xml::escape::escape;

use crate::colors;
use crate::palette::ColorAttributes;
use crate::symbols::{Namespace, Symbol, Symbols};
use crate::tokens::{Kind, Tokens};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

pub(crate) type PropertyName = (Namespace, Symbol);

/// More properties than this for the same text are an error. There are less than 60 in Word,
/// and each is compared with all others.
pub(crate) const MAX_PROPERTIES: usize = 256;

/// One property of text, such as its size.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Property {
    pub name: PropertyName,
    pub value: Value,
    /// Whether the value is the one text has without any formatting.
    is_default: bool,
    /// The way a color is written, which can be its name. In a worksheet, it is the text of the
    /// [`ColorAttributes`].
    pub written: Option<Symbol>,
}

impl PartialEq for Property {
    fn eq(&self, other: &Self) -> bool {
        // There can be other ways to write a default.
        (self.name, self.value) == (other.name, other.value)
    }
}

impl Eq for Property {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Value {
    /// The style, which decides about many properties at once.
    Style(Symbol),
    Fonts(Fonts),
    /// An element that is on or off, and the way it is written.
    Toggle(bool, Symbol),
    /// The color, in hexadecimal if the name is known.
    Highlight(Symbol),
    /// The color in hexadecimal, or empty if its name is not known.
    Color(Symbol),
    /// An attribute of DrawingML.
    Attribute(Symbol),
    Flag(bool),
    /// Any other element as a whole.
    Element(Symbol),
}

/// Whether the color of a highlight is the one that an option calls `value`. White and none
/// are the same.
pub(crate) fn is_highlight(color: &str, value: &str) -> bool {
    let found = HIGHLIGHTS
        .iter()
        .find(|known| colors::is_named(known, color));
    let mut same = HIGHLIGHTS.iter();
    found.is_some_and(|(_, _, shade)| {
        same.any(|known| known.2 == *shade && colors::is_named(known, value))
    })
}

/// Properties of WordprocessingML that are on or off.
const TOGGLES: &[&str] = &[
    "b",
    "bCs",
    "caps",
    "cs",
    "dstrike",
    "emboss",
    "i",
    "iCs",
    "imprint",
    "noProof",
    "oMath",
    "outline",
    "rtl",
    "shadow",
    "smallCaps",
    "snapToGrid",
    "specVanish",
    "strike",
    "vanish",
    "webHidden",
];

/// The colors of a highlight: Word's names, those in Okapi's settings, and hexadecimal.
const HIGHLIGHTS: &[(&str, &str, &str)] = &[
    ("black", "Black", "000000"),
    ("blue", "Blue", "0000FF"),
    ("cyan", "Cyan", "00FFFF"),
    ("green", "Green", "00FF00"),
    ("magenta", "Magenta", "FF00FF"),
    ("red", "Red", "FF0000"),
    ("yellow", "Yellow", "FFFF00"),
    ("white", "White", "FFFFFF"),
    ("darkBlue", "Dark Blue", "000080"),
    ("darkCyan", "Dark Cyan", "008080"),
    ("darkGreen", "Dark Green", "008000"),
    ("darkMagenta", "Dark Magenta", "800080"),
    ("darkRed", "Dark Red", "800000"),
    ("darkYellow", "Dark Yellow", "808000"),
    ("darkGray", "Dark Gray", "808080"),
    ("lightGray", "Light Gray", "C0C0C0"),
    ("none", "None", "FFFFFF"),
];

impl Property {
    pub fn new(name: PropertyName, value: Value) -> Self {
        Self {
            name,
            value,
            is_default: false,
            written: None,
        }
    }

    /// The property that the element at `token` stands for.
    fn read(tokens: &Tokens<'_>, token: usize, symbols: &mut Symbols) -> Result<Self> {
        let local = tokens.local(token);
        let prefix = tokens.prefix(token);
        let namespace = tokens.namespace(token);
        let name = (namespace, symbols.symbol(local));
        let mut written = None;
        // Okapi goes by the usual prefix here, not by the namespace.
        let value = match (prefix, name.1) {
            ("w", Symbol::FONTS) => Value::Fonts(Fonts::read(tokens, token, symbols)?),
            ("w", Symbol::STYLE) => {
                let style = tokens.attribute(token, Namespace::WORD, "val")?;
                Value::Style(symbols.symbol(&style.unwrap_or_default()))
            }
            ("w", Symbol::HIGHLIGHT) => {
                let mut attributes = tokens.attributes(token);
                let color = attributes.find(|a| a.as_ref().map_or(true, |a| a.local == "val"));
                let color = color
                    .transpose()?
                    .map_or("none".into(), |color| color.value);
                let known = HIGHLIGHTS.iter().find(|(name, other_name, hexadecimal)| {
                    color == *name
                        || color.eq_ignore_ascii_case(other_name)
                        || color == *hexadecimal
                });
                let is_default = color == "none";
                let written = Some(symbols.symbol(&color));
                let color = symbols.symbol(known.map_or(&color, |known| known.2));
                return Ok(Self {
                    name,
                    value: Value::Highlight(color),
                    is_default,
                    written,
                });
            }
            ("w", Symbol::COLOR) => {
                let color = tokens
                    .attribute(token, namespace, "val")?
                    .unwrap_or_default();
                written = Some(symbols.symbol(&color));
                let is_hexadecimal =
                    color.len() == 6 && color.bytes().all(|byte| byte.is_ascii_hexdigit());
                let color = match is_hexadecimal {
                    true => &color,
                    false => colors::named(&color).unwrap_or_default(),
                };
                Value::Color(symbols.symbol(color))
            }
            ("w", _) if TOGGLES.binary_search(&local).is_ok() => {
                let on = tokens.attribute(token, Namespace::WORD, "val")?;
                let on = on.is_none_or(|value| is_true(&value));
                return Ok(Self {
                    name,
                    value: Value::Toggle(on, canonical(tokens, token, symbols)?),
                    is_default: !on,
                    written,
                });
            }
            (_, Symbol::COLOR) if namespace == Namespace::SPREADSHEET => {
                let mut color = ColorAttributes::default();
                for attribute in tokens.attributes(token) {
                    let attribute = attribute?;
                    color.add(attribute.local, &attribute.value);
                }
                written = Some(symbols.symbol(&color.to_text()));
                Value::Element(canonical(tokens, token, symbols)?)
            }
            _ => Value::Element(canonical(tokens, token, symbols)?),
        };
        let namespace = match prefix {
            "" => Namespace::NONE,
            _ => namespace,
        };
        // Those without a prefix are in spreadsheets, where the default is not left out.
        let is_default = !prefix.is_empty()
            && has_default(local)
            && tokens
                .attribute(token, namespace, "val")?
                .is_some_and(|value| is_default(local, &value));
        Ok(Self {
            name,
            value,
            is_default,
            written,
        })
    }
}

fn is_true(value: &str) -> bool {
    matches!(value, "true" | "1" | "on")
}

fn has_default(local: &str) -> bool {
    ["none", "nil", "0", "100", "baseline", "noStrike"]
        .iter()
        .any(|value| is_default(local, value))
}

fn is_default(local: &str, value: &str) -> bool {
    match local {
        "brd" | "effect" | "em" | "highlight" | "u" | "cap" | "scheme" => {
            matches!(value, "none" | "nil")
        }
        "kern" | "position" | "baseline" | "spc" => value == "0",
        "w" => value == "100",
        "vertAlign" => value == "baseline",
        "strike" => value == "noStrike",
        _ => false,
    }
}

/// A form of an element that is the same for elements that mean the same, whatever the
/// order of their attributes and their prefixes.
fn canonical(tokens: &Tokens<'_>, start: usize, symbols: &mut Symbols) -> Result<Symbol> {
    // XML cannot contain this character.
    const END: char = '\0';
    let mut form = String::new();
    for token in start..=tokens.partner(start) {
        match tokens.kind(token) {
            Kind::Start => {
                let _ = write!(form, "<{}:", tokens.namespace(token).number());
                form.push_str(tokens.local(token));
                let mut attributes = tokens.attributes(token).collect::<Result<Vec<_>>>()?;
                attributes.sort_by(|a, b| (a.namespace, a.local).cmp(&(b.namespace, b.local)));
                for attribute in attributes {
                    let _ = write!(form, "{END}{}:", attribute.namespace.number());
                    form.extend([attribute.local, "=", &attribute.value]);
                }
                form.push(END);
            }
            Kind::End => form.extend([END, '>']),
            Kind::Text | Kind::Verbatim => {
                form.push('"');
                form.push_str(&tokens.characters(token)?);
                form.push(END);
            }
            Kind::Other => {}
        }
    }
    Ok(symbols.symbol(&form))
}

/// Whether Okapi leaves out this property of text everywhere.
pub(crate) fn is_ignored(tokens: &Tokens<'_>, token: usize) -> bool {
    match tokens.namespace(token) {
        Namespace::WORD => matches!(tokens.local(token), "lang" | "noProof" | "rPrChange"),
        Namespace::DRAWING => tokens.local(token) == "rtl",
        _ => false,
    }
}

/// Reads a `<w:rPr>` or `<a:rPr>`.
pub(crate) fn read_properties(
    tokens: &Tokens<'_>,
    start: usize,
    symbols: &mut Symbols,
) -> Result<Vec<Property>> {
    let mut properties = Vec::new();
    if tokens.prefix(start) == "a" {
        for attribute in tokens.attributes(start) {
            let attribute = attribute?;
            let local = attribute.local;
            if matches!(
                local,
                "err" | "noProof" | "dirty" | "smtClean" | "lang" | "altLang"
            ) {
                continue;
            }
            let is_flag = matches!(local, "b" | "i" | "kumimoji" | "normalizeH");
            let on = is_true(&attribute.value);
            properties.push(Property {
                name: (attribute.namespace, symbols.symbol(local)),
                value: match is_flag {
                    true => Value::Flag(on),
                    false => Value::Attribute(symbols.symbol(&attribute.value)),
                },
                is_default: match is_flag {
                    true => !on,
                    false => is_default(local, &attribute.value),
                },
                written: None,
            });
        }
    }
    let mut token = start + 1;
    while token < tokens.partner(start) {
        if tokens.kind(token) == Kind::Start {
            if !is_ignored(tokens, token) {
                properties.push(Property::read(tokens, token, symbols)?);
            }
            token = tokens.partner(token);
        }
        token += 1;
    }
    match properties.len() {
        ..=MAX_PROPERTIES => Ok(properties),
        _ => Err((tokens.span(start).start, too_many_properties())),
    }
}

pub(crate) fn too_many_properties() -> String {
    format!("text has more than {MAX_PROPERTIES} properties")
}

/// Whether the properties include one with this name.
pub(crate) fn contains(properties: &[Property], name: PropertyName) -> bool {
    properties.iter().any(|property| property.name == name)
}

/// Removes the first property with this name.
pub(crate) fn remove(properties: &mut Vec<Property>, name: PropertyName) {
    if let Some(place) = properties.iter().position(|known| known.name == name) {
        properties.remove(place);
    }
}

/// Replaces the first property with the same name, or adds this one.
pub(crate) fn set(properties: &mut Vec<Property>, property: Property) {
    match properties
        .iter_mut()
        .find(|known| known.name == property.name)
    {
        Some(known) => *known = property,
        None => properties.push(property),
    }
}

/// Puts more specific properties over others.
pub(crate) fn combine(properties: &mut Vec<Property>, mut over: Vec<Property>) {
    for property in properties.iter_mut() {
        if let Some(place) = over.iter().position(|other| other.name == property.name) {
            *property = over.remove(place);
        }
    }
    properties.append(&mut over);
}

/// The properties that change anything when `inherited` ones apply without them.
pub(crate) fn minify(properties: &mut Vec<Property>, inherited: &[Property]) {
    properties.retain(|property| {
        let is_repeated = inherited.contains(property);
        let is_default = property.is_default && !contains(inherited, property.name);
        !is_repeated && !is_default
    });
}

/// Whether all of `properties` are in `other`. No properties are only in no properties.
pub(crate) fn is_subset(properties: &[Property], other: &[Property]) -> bool {
    match properties {
        [] => other.is_empty(),
        _ => properties.iter().all(|property| other.contains(property)),
    }
}

pub(crate) fn fonts(properties: &[Property]) -> Option<(PropertyName, Fonts)> {
    properties.iter().find_map(|property| match property.value {
        Value::Fonts(fonts) => Some((property.name, fonts)),
        _ => None,
    })
}

/// The fonts of text. There is one for each kind of characters.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Fonts {
    values: [Option<Symbol>; 9],
    /// The bits of the fonts that the characters in the text use.
    used: u16,
}

/// The fonts in the order of [`Fonts::values`]. A font from a theme follows the plain one.
const FONTS: [&str; 9] = [
    "ascii",
    "asciiTheme",
    "hAnsi",
    "hAnsiTheme",
    "cs",
    "cstheme",
    "eastAsia",
    "eastAsiaTheme",
    "hint",
];
const ASCII: usize = 0;
const HIGH_ANSI: usize = 2;
const COMPLEX: usize = 4;
const EAST_ASIAN: usize = 6;
const HINT: usize = 8;

impl PartialEq for Fonts {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Eq for Fonts {}

impl Fonts {
    fn read(tokens: &Tokens<'_>, token: usize, symbols: &mut Symbols) -> Result<Self> {
        let mut fonts = Self::default();
        for attribute in tokens.attributes(token) {
            let attribute = attribute?;
            let font = FONTS.iter().position(|&font| font == attribute.local);
            if let Some(font) = font.filter(|_| attribute.namespace == tokens.namespace(token)) {
                fonts.values[font] = Some(symbols.symbol(&attribute.value));
            }
        }
        Ok(fonts)
    }

    /// Writes the attributes of the element that starts at `element`, if there is one, with
    /// these fonts instead of others. All attributes get `prefix`.
    pub fn attributes(
        &self,
        tokens: &Tokens<'_>,
        element: Option<usize>,
        symbols: &Symbols,
        prefix: &str,
    ) -> Result<String> {
        let mut values: [Option<Cow<'_, str>>; 9] = Default::default();
        if let Some(element) = element {
            for attribute in tokens.attributes(element) {
                let attribute = attribute?;
                if let Some(font) = FONTS.iter().position(|&font| font == attribute.local) {
                    values[font] = Some(attribute.value);
                }
            }
        }
        for (font, value) in self.values.iter().enumerate() {
            let Some(value) = value.map(|value| symbols.text(value)) else {
                continue;
            };
            if values[font].as_deref() != Some(value) {
                values[font] = Some(value.into());
                // A theme would count first.
                if font < HINT && font % 2 == 0 && self.values[font + 1].is_none() {
                    values[font + 1] = None;
                }
            }
        }
        let mut written = String::new();
        for (name, value) in FONTS.iter().zip(values) {
            if let Some(value) = value {
                let _ = write!(written, " {prefix}{name}=\"{}\"", escape(&*value));
            }
        }
        Ok(written)
    }

    fn uses(&self, font: usize) -> bool {
        self.used & (1 << font) != 0
    }

    pub fn is_empty(&self) -> bool {
        self.values == [None; 9]
    }

    pub fn is_used_for_complex_scripts(&self) -> bool {
        self.uses(COMPLEX) || self.uses(COMPLEX + 1)
    }

    pub fn is_used_for_other_scripts(&self) -> bool {
        let complex = 0b11 << COMPLEX;
        self.used & !complex != 0
    }

    /// Notes which fonts the characters of `text` need.
    pub fn detect(&mut self, text: &str, is_east_asian: bool) {
        if text.is_empty() {
            return;
        }
        let kinds = characters_in(text);
        let mut mark = |font: usize| {
            let theme = usize::from(self.values[font + 1].is_some());
            self.used |= 1 << (font + theme);
        };
        for (kind, font) in [
            (BASIC, ASCII),
            (LATIN, HIGH_ANSI),
            (COMPLEX_SCRIPT, COMPLEX),
            (OTHER, EAST_ASIAN),
        ] {
            if kinds & kind != 0 {
                mark(font);
            }
        }
        if kinds & QUOTES != 0 {
            mark(match is_east_asian {
                true => EAST_ASIAN,
                false => HIGH_ANSI,
            });
        }
    }

    /// Whether text in both looks the same with the fonts of either.
    pub fn agree_with(&self, other: &Self) -> bool {
        let hints = match (self.values[HINT], other.values[HINT]) {
            (Some(hint), Some(other)) => hint == other,
            (None, None) => true,
            (Some(_), None) => !self.has_hinted_font(),
            (None, Some(_)) => !other.has_hinted_font(),
        };
        let used = |fonts: &Self, font| {
            // The theme counts first.
            let font = [font + 1, font].into_iter().find(|&font| fonts.uses(font));
            font.map(|font| fonts.values[font])
        };
        hints
            && [ASCII, HIGH_ANSI, COMPLEX, EAST_ASIAN].iter().all(|&font| {
                match (used(self, font), used(other, font)) {
                    (Some(font), Some(other)) => font == other,
                    _ => true,
                }
            })
    }

    fn has_hinted_font(&self) -> bool {
        let font = match self.values[HINT] {
            Some(Symbol::DEFAULT) => HIGH_ANSI,
            Some(Symbol::COMPLEX_SCRIPT) => COMPLEX,
            Some(Symbol::EAST_ASIA) => EAST_ASIAN,
            _ => return false,
        };
        self.values[font].is_some() || self.values[font + 1].is_some()
    }

    /// The fonts for texts that belong together. Those that neither uses are left out,
    /// unless they are the same.
    pub fn merge(&self, other: &Self) -> Self {
        let mut merged = Self {
            used: self.used | other.used,
            ..*self
        };
        for (font, value) in merged.values.iter_mut().enumerate() {
            let other_value = other.values[font];
            *value = match *value {
                value if font == HINT => value.or(other_value),
                value if value == other_value || self.uses(font) => value,
                _ if other.uses(font) => other_value,
                _ => None,
            };
        }
        merged
    }
}

/// Kinds of characters, for each of which Word can use another font.
const BASIC: u8 = 1;
const LATIN: u8 = 1 << 1;
const COMPLEX_SCRIPT: u8 = 1 << 2;
const QUOTES: u8 = 1 << 3;
const OTHER: u8 = 1 << 4;

fn characters_in(text: &str) -> u8 {
    let mut kinds = 0;
    let mut line_ends = 0;
    let mut kind_of_line_end = 0;
    for character in text.chars() {
        let kind = kind_of(character);
        kinds |= kind;
        if matches!(character, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            line_ends += 1;
            kind_of_line_end = kind;
        }
    }
    // Okapi uses patterns such as `.*[a-z].*` for the whole text. The dots do not stand
    // for line ends.
    match line_ends {
        0 => {}
        1 => kinds = kind_of_line_end,
        _ => kinds = 0,
    }
    match kinds {
        0 => OTHER,
        _ => kinds,
    }
}

fn kind_of(character: char) -> u8 {
    match character {
        '\0'..='\u{7F}' => BASIC,
        '\u{2018}'..='\u{201E}' => QUOTES,
        '\u{80}'..='\u{A6}'
        | '\u{A9}'..='\u{AF}'
        | '\u{B2}'..='\u{B3}'
        | '\u{B5}'..='\u{D6}'
        | '\u{D8}'..='\u{F6}'
        | '\u{F8}'..='\u{58F}'
        | '\u{10A0}'..='\u{10FF}'
        | '\u{1200}'..='\u{137F}'
        | '\u{13A0}'..='\u{177F}'
        | '\u{1D00}'..='\u{1D7F}'
        | '\u{1E00}'..='\u{1FFF}'
        | '\u{2000}'..='\u{200B}'
        | '\u{2010}'..='\u{2017}'
        | '\u{201F}'..='\u{2029}'
        | '\u{2030}'..='\u{2046}'
        | '\u{204A}'..='\u{245F}'
        | '\u{27C0}'..='\u{2BFF}'
        | '\u{FB00}'..='\u{FB17}'
        | '\u{FE50}'..='\u{FE6F}'
        | '\u{F000}'..='\u{F0FF}' => LATIN,
        '\u{590}'..='\u{74F}'
        | '\u{780}'..='\u{7BF}'
        | '\u{900}'..='\u{109F}'
        | '\u{1780}'..='\u{18AF}'
        | '\u{200C}'..='\u{200F}'
        | '\u{202A}'..='\u{202F}'
        | '\u{2670}'..='\u{2671}'
        | '\u{FB1D}'..='\u{FB4F}' => COMPLEX_SCRIPT,
        '\u{3099}'..='\u{309A}' => OTHER,
        _ => 0,
    }
}
