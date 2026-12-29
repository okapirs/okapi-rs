//! Names and values as numbers, which are quick to compare.

use std::collections::HashMap;
use std::rc::Rc;

/// The namespace of an element or an attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub(crate) struct Namespace(u32);

/// A string that has been seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Symbol(u32);

const NAMESPACES: &[&str] = &[
    "",
    "http://www.w3.org/XML/1998/namespace",
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://schemas.openxmlformats.org/drawingml/2006/main",
    "http://schemas.openxmlformats.org/officeDocument/2006/math",
    "http://schemas.openxmlformats.org/markup-compatibility/2006",
    "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
];

/// Those that documents have which follow the standard strictly. Their
/// elements are the same.
const STRICT: [(&str, Namespace); 2] = [
    (
        "http://purl.oclc.org/ooxml/drawingml/main",
        Namespace::DRAWING,
    ),
    (
        "http://purl.oclc.org/ooxml/spreadsheetml/main",
        Namespace::SPREADSHEET,
    ),
];

impl Namespace {
    pub const NONE: Self = Self(0);
    pub const XML: Self = Self(1);
    /// Of WordprocessingML, but not in documents that follow the standard strictly.
    /// Like Okapi, this handles those as if they had other elements.
    pub const WORD: Self = Self(2);
    pub const DRAWING: Self = Self(3);
    pub const MATH: Self = Self(4);
    pub const COMPATIBILITY: Self = Self(5);
    pub const SPREADSHEET: Self = Self(6);

    /// Different for each namespace.
    pub fn number(self) -> u32 {
        self.0
    }
}

macro_rules! symbols {
    ($($name:ident $text:literal,)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u32)]
        enum Known { $($name,)* }

        impl Symbol {
            $(pub const $name: Self = Self(Known::$name as u32);)*
        }

        const SYMBOLS: &[&str] = &[$($text,)*];
    };
}

symbols! {
    BOLD "b",
    BOLD_COMPLEX "bCs",
    ITALIC "i",
    ITALIC_COMPLEX "iCs",
    SIZE "sz",
    SIZE_COMPLEX "szCs",
    FONTS "rFonts",
    STYLE "rStyle",
    HIGHLIGHT "highlight",
    SHADE "shd",
    COLOR "color",
    VANISH "vanish",
    WHITE "FFFFFF",
    BLACK "000000",
    DEFAULT "default",
    COMPLEX_SCRIPT "cs",
    EAST_ASIA "eastAsia",
    ZERO "0",
}

#[derive(Debug)]
pub(crate) struct Symbols {
    namespaces: HashMap<Box<str>, Namespace>,
    symbols: HashMap<Rc<str>, Symbol>,
    texts: Vec<Rc<str>>,
}

impl Default for Symbols {
    fn default() -> Self {
        let namespaces = NAMESPACES.iter().copied().zip((0..).map(Namespace));
        let texts: Vec<Rc<str>> = SYMBOLS.iter().map(|&text| text.into()).collect();
        let symbols = texts.iter().cloned().zip(0..);
        Self {
            namespaces: namespaces
                .chain(STRICT)
                .map(|(uri, namespace)| (uri.into(), namespace))
                .collect(),
            symbols: symbols.map(|(text, i)| (text, Symbol(i))).collect(),
            texts,
        }
    }
}

impl Symbols {
    pub fn namespace(&mut self, uri: &str) -> Namespace {
        if let Some(namespace) = self.namespaces.get(uri) {
            return *namespace;
        }
        let namespace = Namespace(self.namespaces.len() as u32);
        self.namespaces.insert(uri.into(), namespace);
        namespace
    }

    pub fn symbol(&mut self, text: &str) -> Symbol {
        if let Some(symbol) = self.symbols.get(text) {
            return *symbol;
        }
        let symbol = Symbol(self.symbols.len() as u32);
        let text: Rc<str> = text.into();
        self.symbols.insert(Rc::clone(&text), symbol);
        self.texts.push(text);
        symbol
    }

    pub fn text(&self, symbol: Symbol) -> &str {
        &self.texts[symbol.0 as usize]
    }
}
