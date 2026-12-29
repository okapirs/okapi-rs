//! The styles of a Word document, as far as they decide how text looks.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::numbering::{ListLevel, ParagraphList};
use crate::properties::{
    MAX_PROPERTIES, Property, Value, combine, read_properties, too_many_properties,
};
use crate::symbols::{Namespace, Symbol, Symbols};
use crate::tokens::{Kind, Tokens};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum StyleKind {
    Paragraph,
    Character,
    /// Of tables and lists.
    Other,
}

#[derive(Debug)]
struct Style {
    kind: StyleKind,
    parent: Option<Symbol>,
    /// The character style that goes with a paragraph style, and the other way round.
    link: Option<Symbol>,
    properties: Vec<Property>,
    list: ListLevel,
}

/// The properties for the styles of a paragraph and of text in it.
type Combined = HashMap<(Option<Symbol>, Option<Symbol>), Rc<[Property]>>;

/// The properties of a style and of those with the given kind that it is based on.
type Resolved = HashMap<(Symbol, StyleKind), Rc<[Property]>>;

/// All lists of properties together can have this many, which take 20 MB. Large documents
/// have some thousands.
const MAX_TOTAL: usize = 200_000;

/// The styles of a document, none by default.
#[derive(Debug, Default)]
pub(crate) struct Styles {
    /// The properties of all text.
    defaults: Vec<Property>,
    default_list: ListLevel,
    styles: HashMap<Symbol, Style>,
    default_paragraph: Option<Symbol>,
    default_character: Option<Symbol>,
    combined: RefCell<Combined>,
    resolved: RefCell<Resolved>,
    /// The lists of paragraphs with a style, or without one.
    lists: RefCell<HashMap<Option<Symbol>, ListLevel>>,
    /// How many properties are in the lists above.
    total: Cell<usize>,
}

/// A style and those that it is based on.
struct Line {
    styles: Vec<Symbol>,
    /// How many of the last ones are based on each other.
    repeated: usize,
    /// The one after these, if it is known what that has.
    next: Option<Symbol>,
}

impl Line {
    /// The styles, each of them after those that it is based on. Those that are based on each
    /// other come twice, so that in the end each of them has what all of them have.
    fn styles(&self) -> impl Iterator<Item = Symbol> {
        let repeated = &self.styles[self.styles.len() - self.repeated..];
        repeated
            .iter()
            .rev()
            .chain(self.styles.iter().rev())
            .copied()
    }
}

impl Styles {
    pub fn read(text: &str, symbols: &mut Symbols) -> Result<Self> {
        let tokens = Tokens::new(text, symbols)?;
        let mut styles = Self::default();
        let mut token = 0;
        // The defaults count only if they come first.
        let mut is_first = true;
        while token < tokens.len() {
            let is_defaults = tokens.starts(token, "docDefaults");
            let is_style = tokens.starts(token, "style");
            if is_defaults && is_first {
                styles.read_defaults(&tokens, token, symbols)?;
            } else if is_style {
                styles.read_style(&tokens, token, symbols)?;
            }
            if is_defaults || is_style || tokens.starts(token, "latentStyles") {
                is_first = false;
                token = tokens.partner(token);
            }
            token += 1;
        }
        Ok(styles)
    }

    fn read_defaults(
        &mut self,
        tokens: &Tokens<'_>,
        start: usize,
        symbols: &mut Symbols,
    ) -> Result<()> {
        let mut token = start + 1;
        while token < tokens.partner(start) {
            if tokens.kind(token) == Kind::Start {
                match tokens.local(token) {
                    "rPr" => self.defaults = read_properties(tokens, token, symbols)?,
                    "pPr" => self.default_list = ListLevel::of(tokens, token, symbols)?,
                    // Go into the others.
                    _ => {
                        token += 1;
                        continue;
                    }
                }
                token = tokens.partner(token);
            }
            token += 1;
        }
        // To write down the default is the same as to leave it out.
        let namespace = tokens.namespace(start);
        let has = |name| self.defaults.iter().any(|property| property.name.1 == name);
        let mut missing = Vec::new();
        if !has(Symbol::SHADE) && !has(Symbol::HIGHLIGHT) {
            let none = symbols.symbol("none");
            missing.push((Symbol::HIGHLIGHT, Value::Highlight(Symbol::WHITE), none));
        }
        if !has(Symbol::COLOR) {
            missing.push((Symbol::COLOR, Value::Color(Symbol::BLACK), Symbol::BLACK));
        }
        let missing = missing.into_iter().map(|(name, value, written)| {
            let mut property = Property::new((namespace, name), value);
            property.written = Some(written);
            property
        });
        self.defaults.extend(missing);
        Ok(())
    }

    fn read_style(
        &mut self,
        tokens: &Tokens<'_>,
        start: usize,
        symbols: &mut Symbols,
    ) -> Result<()> {
        let attribute = |name| tokens.attribute(start, tokens.namespace(start), name);
        let kind = match attribute("type")?.as_deref() {
            Some("character") => StyleKind::Character,
            Some("table" | "numbering") => StyleKind::Other,
            _ => StyleKind::Paragraph,
        };
        let id = symbols.symbol(&attribute("styleId")?.unwrap_or_default());
        let is_default = attribute("default")?;
        if is_default.is_some_and(|value| matches!(&*value, "1" | "true" | "on")) {
            match kind {
                StyleKind::Paragraph => self.default_paragraph = Some(id),
                StyleKind::Character => self.default_character = Some(id),
                StyleKind::Other => {}
            }
        }
        let mut style = Style {
            kind,
            parent: None,
            link: None,
            properties: Vec::new(),
            list: ListLevel::default(),
        };
        let mut token = start + 1;
        while token < tokens.partner(start) {
            if tokens.kind(token) == Kind::Start {
                let mut value = || {
                    let value = tokens.attribute(token, Namespace::WORD, "val")?;
                    Ok(value.map(|value| symbols.symbol(&value)))
                };
                match tokens.local(token) {
                    "basedOn" => style.parent = value()?,
                    "link" => style.link = value()?,
                    "rPr" => style.properties = read_properties(tokens, token, symbols)?,
                    "pPr" => style.list = ListLevel::of(tokens, token, symbols)?,
                    _ => {}
                }
                token = tokens.partner(token);
            }
            token += 1;
        }
        self.styles.insert(id, style);
        Ok(())
    }

    /// The properties of text without any of its own.
    pub fn combined(
        &self,
        paragraph_style: Option<Symbol>,
        text_style: Option<Symbol>,
    ) -> std::result::Result<Rc<[Property]>, String> {
        let of_kind = |id: Option<Symbol>, kind| {
            id.filter(|id| self.styles.get(id).is_some_and(|style| style.kind == kind))
        };
        let paragraph = of_kind(paragraph_style, StyleKind::Paragraph);
        let text = of_kind(text_style, StyleKind::Character);
        let key = (paragraph, text);
        if let Some(combined) = self.combined.borrow().get(&key) {
            return Ok(Rc::clone(combined));
        }
        let mut combined = self.defaults.clone();

        let of_paragraph = paragraph.or(self.default_paragraph);
        let of_paragraph = self.of_style(of_paragraph, StyleKind::Paragraph)?;
        combine(&mut combined, of_paragraph.to_vec());

        let mut of_text = match (text, paragraph) {
            (Some(_), Some(paragraph)) => {
                let link = self.styles[&paragraph].link;
                self.of_style(link, StyleKind::Paragraph)?.to_vec()
            }
            _ => Vec::new(),
        };
        let text = text.or(self.default_character);
        combine(
            &mut of_text,
            self.of_style(text, StyleKind::Character)?.to_vec(),
        );
        combine(&mut combined, of_text);

        let combined = self.shared(combined)?;
        self.combined.borrow_mut().insert(key, Rc::clone(&combined));
        Ok(combined)
    }

    /// The properties of a style and those of the given kind that it is based on.
    fn of_style(
        &self,
        id: Option<Symbol>,
        kind: StyleKind,
    ) -> std::result::Result<Rc<[Property]>, String> {
        let mut resolved = self.resolved.borrow_mut();
        let id = id.filter(|id| self.styles.contains_key(id));
        let line = self.line_of(id, kind, |id| resolved.contains_key(&(id, kind)));
        let known = line.next.and_then(|id| resolved.get(&(id, kind)));
        let mut properties = known.map_or_else(Rc::default, Rc::clone);
        for id in line.styles() {
            let own = &self.styles[&id].properties;
            if !own.is_empty() {
                let mut combined = properties.to_vec();
                combine(&mut combined, own.clone());
                properties = self.shared(combined)?;
            }
            resolved.insert((id, kind), Rc::clone(&properties));
        }
        Ok(properties)
    }

    /// The styles that one is based on, up to the first that `is_known`.
    fn line_of(
        &self,
        id: Option<Symbol>,
        kind: StyleKind,
        is_known: impl Fn(Symbol) -> bool,
    ) -> Line {
        let mut places = HashMap::new();
        let mut line = Line {
            styles: Vec::new(),
            repeated: 0,
            next: id,
        };
        while let Some(id) = line.next.filter(|&id| !is_known(id)) {
            if let Some(&place) = places.get(&id) {
                line.repeated = line.styles.len() - place;
                line.next = None;
                break;
            }
            places.insert(id, line.styles.len());
            line.styles.push(id);
            line.next = self.styles[&id].parent.filter(|parent| {
                let parent = self.styles.get(parent);
                parent.is_some_and(|style| style.kind == kind)
            });
        }
        line
    }

    /// The list that a paragraph belongs to.
    pub fn list_of(&self, paragraph: &ParagraphList) -> ListLevel {
        let mut lists = self.lists.borrow_mut();
        if let Some(known) = lists.get(&paragraph.style) {
            return paragraph.own.or(*known);
        }
        let is_known = |id: &Symbol| self.styles.contains_key(id);
        let next = paragraph.style.filter(is_known);
        let next = next.or(self.default_paragraph.filter(is_known));
        let line = self.line_of(next, StyleKind::Paragraph, |id| {
            lists.contains_key(&Some(id))
        });
        let known = line.next.and_then(|id| lists.get(&Some(id)));
        let mut list = known.copied().unwrap_or(self.default_list);
        for id in line.styles() {
            list = self.styles[&id].list.or(list);
            lists.insert(Some(id), list);
        }
        lists.insert(paragraph.style, list);
        paragraph.own.or(list)
    }

    fn shared(&self, properties: Vec<Property>) -> std::result::Result<Rc<[Property]>, String> {
        if properties.len() > MAX_PROPERTIES {
            return Err(too_many_properties());
        }
        self.total.set(self.total.get() + properties.len());
        if self.total.get() > MAX_TOTAL {
            return Err("the styles have too many properties".to_owned());
        }
        Ok(properties.into())
    }
}
