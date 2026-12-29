//! The formatting that the text of a slide has from its shape, the layout and the master.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::properties::{MAX_PROPERTIES, Property, combine, read_properties, too_many_properties};
use crate::symbols::{Namespace, Symbol, Symbols};
use crate::tokens::{Kind, Tokens, children};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// The elements with formatting for paragraphs by their level.
pub(crate) const STYLES: [&str; 6] = [
    "defaultTextStyle",
    "lstStyle",
    "bodyStyle",
    "otherStyle",
    "titleStyle",
    "notesStyle",
];

type Properties = Rc<[Property]>;

/// What one such element says about text.
#[derive(Debug, Default)]
struct Levels {
    /// For paragraphs of other levels.
    others: Level,
    /// By the level as paragraphs give it, which starts from 0.
    levels: Vec<(Symbol, Level)>,
}

/// What a style says about the paragraphs of one level.
#[derive(Debug, Default)]
struct Level {
    /// Beginning with 0, like the name of the level.
    number: u8,
    text: Properties,
    side: Side,
}

/// Where the lines of a paragraph are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Alignment {
    Left,
    Right,
    /// Such as in the middle, which has nothing to do with the direction.
    Other,
}

/// The side of a paragraph and the direction of its text, as far as they are known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Side {
    pub alignment: Option<Alignment>,
    pub right_to_left: Option<bool>,
}

impl Side {
    /// Reads the properties of a paragraph.
    pub fn read(tokens: &Tokens<'_>, properties: usize) -> Result<Self> {
        let attribute = |name| tokens.attribute(properties, Namespace::NONE, name);
        let right_to_left = attribute("rtl")?;
        Ok(Self {
            alignment: attribute("algn")?.map(|value| match &*value {
                "l" => Alignment::Left,
                "r" => Alignment::Right,
                _ => Alignment::Other,
            }),
            right_to_left: right_to_left.map(|value| is_true(&value)),
        })
    }

    /// Takes what is not known from another one.
    pub fn or(self, other: Self) -> Self {
        Self {
            alignment: self.alignment.or(other.alignment),
            right_to_left: self.right_to_left.or(other.right_to_left),
        }
    }
}

pub(crate) fn is_true(value: &str) -> bool {
    matches!(value, "1" | "true" | "on")
}

impl Levels {
    /// Nothing if it makes no difference.
    fn read(tokens: &Tokens<'_>, start: usize, symbols: &mut Symbols) -> Result<Option<Rc<Self>>> {
        let mut style = Self::default();
        for token in children(tokens, start) {
            let name = tokens.local(token);
            let level = name
                .strip_prefix("lvl")
                .and_then(|name| name.strip_suffix("pPr"));
            let level = level.and_then(|level| level.parse::<u8>().ok());
            let level = level.filter(|level| (1..=9).contains(level));
            // The one for others counts only before all levels.
            let is_for_others = name == "defPPr" && style.levels.is_empty();
            if level.is_none() && !is_for_others {
                continue;
            }
            let mut properties = Properties::default();
            let side = Side::read(tokens, token)?;
            for inner in children(tokens, token) {
                if tokens.local(inner) == "defRPr" {
                    properties = read_properties(tokens, inner, symbols)?.into();
                }
            }
            match level {
                Some(level) => {
                    let number = level - 1;
                    let name = symbols.symbol(&number.to_string());
                    style.levels.retain(|(known, _)| *known != name);
                    let text = properties;
                    style.levels.push((name, Level { number, text, side }));
                }
                None => {
                    style.others = Level {
                        number: 0,
                        text: properties,
                        side,
                    }
                }
            }
        }
        let others = &style.others;
        let is_empty = others.text.is_empty() && others.side == Side::default();
        let is_empty = is_empty && style.levels.is_empty();
        Ok((!is_empty).then(|| Rc::new(style)))
    }

    fn of_level(&self, level: Symbol) -> Option<&Properties> {
        let mut levels = self.levels.iter();
        levels
            .find(|(known, _)| *known == level)
            .map(|(_, level)| &level.text)
    }

    /// What it says about paragraphs of a level.
    fn side_of(&self, level: u8) -> Side {
        let mut levels = self.levels.iter().map(|(_, level)| level);
        let level = levels.find(|known| known.number == level);
        let side = level.map(|level| level.side).unwrap_or_default();
        side.or(self.others.side)
    }
}

/// The formatting for the paragraphs of one shape or cell.
#[derive(Debug, Default)]
pub(crate) struct ListStyle {
    /// The more specific ones come after the others.
    layers: Vec<Rc<Levels>>,
    combined: RefCell<HashMap<Symbol, Properties>>,
    /// For all levels that no layer has.
    others: OnceCell<Properties>,
}

impl ListStyle {
    fn new(layers: impl IntoIterator<Item = Option<Rc<Levels>>>) -> Self {
        Self {
            layers: layers.into_iter().flatten().collect(),
            combined: RefCell::default(),
            others: OnceCell::new(),
        }
    }

    /// The style in an element of the document, such as `<p:defaultTextStyle>`.
    pub fn read(tokens: &Tokens<'_>, start: usize, symbols: &mut Symbols) -> Result<Self> {
        Ok(Self::new([Levels::read(tokens, start, symbols)?]))
    }

    /// The side of paragraphs of a level that do not say it themselves.
    pub fn side_of(&self, level: u8) -> Side {
        let layers = self.layers.iter().rev();
        layers.fold(Side::default(), |side, layer| side.or(layer.side_of(level)))
    }

    /// The properties of text without any of its own.
    pub fn of_level(&self, level: Option<Symbol>) -> std::result::Result<Properties, String> {
        let level = level.unwrap_or(Symbol::ZERO);
        if let Some(known) = self.combined.borrow().get(&level) {
            return Ok(Rc::clone(known));
        }
        let of_level = |layer| Levels::of_level(layer, level);
        let layers = || self.layers.iter().map(|layer| &**layer);
        let found: Vec<&Properties> = layers().filter_map(of_level).collect();
        if !found.is_empty() {
            let combined = combine_all(found)?;
            let mut known = self.combined.borrow_mut();
            known.insert(level, Rc::clone(&combined));
            return Ok(combined);
        }
        // A document can have any number of such levels.
        if let Some(others) = self.others.get() {
            return Ok(Rc::clone(others));
        }
        let others = combine_all(layers().map(|layer| &layer.others.text).collect())?;
        Ok(Rc::clone(self.others.get_or_init(|| others)))
    }
}

/// The properties of several styles, of which the later ones count more.
fn combine_all(mut styles: Vec<&Properties>) -> std::result::Result<Properties, String> {
    styles.retain(|properties| !properties.is_empty());
    Ok(match styles.as_slice() {
        [] => Properties::default(),
        [single] => Rc::clone(single),
        [first, others @ ..] => {
            let mut combined = first.to_vec();
            for over in others {
                combine(&mut combined, over.to_vec());
                if combined.len() > MAX_PROPERTIES {
                    return Err(too_many_properties());
                }
            }
            combined.into()
        }
    })
}

/// What a shape is for: its type, such as `title`, and its number among those of the layout.
type Placeholder<'t> = (Cow<'t, str>, Cow<'t, str>);

fn placeholder<'t>(tokens: &Tokens<'t>, token: usize) -> Result<Placeholder<'t>> {
    let attribute = |name| tokens.attribute(token, Namespace::NONE, name);
    Ok((
        attribute("type")?.unwrap_or("obj".into()),
        attribute("idx")?.unwrap_or("0".into()),
    ))
}

/// What a placeholder has in common with that of the master. PowerPoint finds that by this, and
/// the one of the layout by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Title,
    Date,
    Footer,
    Header,
    Number,
    Body,
}

impl Role {
    fn of(kind: &str) -> Self {
        match kind {
            "title" | "ctrTitle" => Self::Title,
            "dt" => Self::Date,
            "ftr" => Self::Footer,
            "hdr" => Self::Header,
            "sldNum" => Self::Number,
            _ => Self::Body,
        }
    }
}

/// The styles that a slide has from the part it is based on.
#[derive(Debug, Default)]
enum Base {
    #[default]
    None,
    /// Those of a master.
    Master {
        title: Option<Rc<Levels>>,
        body: Option<Rc<Levels>>,
        other: Option<Rc<Levels>>,
    },
    NotesMaster(Option<Rc<Levels>>),
    /// The layout of a slide, and such.
    Part(Rc<SlideStyles>),
}

/// The styles of the shapes in a slide, layout or master.
#[derive(Debug, Default)]
pub(crate) struct SlideStyles {
    base: Base,
    shapes: HashMap<String, Rc<Levels>>,
    placeholders: HashMap<(String, String), Rc<Levels>>,
    /// The first placeholder for each purpose.
    by_role: HashMap<Role, Option<Rc<Levels>>>,
    /// Those by their number.
    by_index: HashMap<String, (Role, Option<Rc<Levels>>)>,
    /// Those of the cells of tables, by the frame that the table is in.
    cells: HashMap<String, CellStyles>,
}

/// The styles of the cells of a table by their number.
type CellStyles = HashMap<u32, Rc<Levels>>;

/// Where the cells of a table have their styles from.
enum CellLayer<'s> {
    /// All have the same one.
    Same(Option<&'s Rc<Levels>>),
    Own(Option<&'s CellStyles>),
}

impl SlideStyles {
    /// Reads those of a slide, a layout or a master. Only the first two can have a `base`.
    pub fn read(
        tokens: &Tokens<'_>,
        symbols: &mut Symbols,
        base: Option<Rc<Self>>,
    ) -> Result<Self> {
        let mut styles = Self {
            base: base.map_or(Base::None, Base::Part),
            ..Self::default()
        };
        let (mut title, mut body, mut other, mut notes) = Default::default();
        let mut master = "";
        let mut token = 0;
        while token < tokens.len() {
            if tokens.kind(token) == Kind::Start {
                match tokens.local(token) {
                    "sp" => styles.read_shape(tokens, token, symbols)?,
                    "graphicFrame" => styles.read_frame(tokens, token, symbols)?,
                    "titleStyle" => title = Levels::read(tokens, token, symbols)?,
                    "bodyStyle" => body = Levels::read(tokens, token, symbols)?,
                    "otherStyle" => other = Levels::read(tokens, token, symbols)?,
                    "notesStyle" => notes = Levels::read(tokens, token, symbols)?,
                    name @ ("sldMaster" | "notesMaster") => {
                        master = name;
                        token += 1;
                        continue;
                    }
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
        match master {
            "sldMaster" => styles.base = Base::Master { title, body, other },
            "notesMaster" => styles.base = Base::NotesMaster(notes),
            _ => {}
        }
        Ok(styles)
    }

    fn read_shape(
        &mut self,
        tokens: &Tokens<'_>,
        start: usize,
        symbols: &mut Symbols,
    ) -> Result<()> {
        let mut id = None;
        let mut kind = None;
        let mut style = None;
        let mut token = start + 1;
        while token < tokens.partner(start) {
            if tokens.kind(token) == Kind::Start {
                match tokens.local(token) {
                    "cNvPr" => id = tokens.attribute(token, Namespace::NONE, "id")?,
                    "ph" => kind = Some(placeholder(tokens, token)?),
                    "lstStyle" => {
                        style = Levels::read(tokens, token, symbols)?;
                        token = tokens.partner(token);
                    }
                    _ => {}
                }
            }
            token += 1;
        }
        // The last one with an identifier counts.
        if let Some(id) = id {
            set(&mut self.shapes, id.into_owned(), &style);
        }
        if let Some((kind, index)) = kind {
            let role = Role::of(&kind);
            self.by_role.entry(role).or_insert_with(|| style.clone());
            let numbered = self.by_index.entry(index.clone().into_owned());
            // A title has no number, which is the same as 0.
            let numbered = numbered.or_insert_with(|| (role, style.clone()));
            if numbered.0 != Role::Body && role == Role::Body {
                *numbered = (role, style.clone());
            }
            let key = (kind.into_owned(), index.into_owned());
            set(&mut self.placeholders, key, &style);
        }
        Ok(())
    }

    fn read_frame(
        &mut self,
        tokens: &Tokens<'_>,
        start: usize,
        symbols: &mut Symbols,
    ) -> Result<()> {
        let mut id = String::new();
        let mut cell = 0;
        // The identifier can be long, so it is not looked up for each cell.
        let mut cells: Vec<(u32, Option<Rc<Levels>>)> = Vec::new();
        let mut token = start + 1;
        while token < tokens.partner(start) {
            if tokens.kind(token) == Kind::Start {
                match tokens.local(token) {
                    "cNvPr" => {
                        self.set_cells(std::mem::take(&mut id), &mut cells);
                        let value = tokens.attribute(token, Namespace::NONE, "id")?;
                        id = value.unwrap_or_default().into_owned();
                    }
                    "tc" => cell += 1,
                    "lstStyle" => {
                        cells.push((cell, Levels::read(tokens, token, symbols)?));
                        token = tokens.partner(token);
                    }
                    _ => {}
                }
            }
            token += 1;
        }
        self.set_cells(id, &mut cells);
        Ok(())
    }

    fn set_cells(&mut self, frame: String, cells: &mut Vec<(u32, Option<Rc<Levels>>)>) {
        if cells.is_empty() {
            return;
        }
        let known = self.cells.entry(frame).or_default();
        for (cell, style) in cells.drain(..) {
            set(known, cell, &style);
        }
    }

    fn of_shape(&self, id: &str) -> ListStyle {
        ListStyle::new([self.shapes.get(id).cloned()])
    }

    fn of_placeholder(&self, kind: Placeholder<'_>) -> ListStyle {
        let (kind, index) = kind;
        let key = (kind.into_owned(), index.into_owned());
        let mut layers = Vec::new();
        self.add_placeholder(&key, &mut layers);
        ListStyle::new(layers)
    }

    fn add_placeholder(&self, key: &(String, String), layers: &mut Vec<Option<Rc<Levels>>>) {
        match &self.base {
            Base::None => {}
            Base::Master { title, body, other } => layers.push(
                match &*key.0 {
                    "title" | "ctrTitle" => title,
                    "subTitle" | "body" | "obj" => body,
                    _ => other,
                }
                .clone(),
            ),
            Base::NotesMaster(style) => layers.push(style.clone()),
            Base::Part(base) => base.add_placeholder(key, layers),
        }
        layers.push(self.placeholders.get(key).cloned());
    }

    /// The styles that say the side of a placeholder, as in PowerPoint. Okapi looks for both the
    /// type and the number in the layout and in the master, which gives other codes than this.
    fn sides_of(&self, (kind, index): &(String, String)) -> ListStyle {
        let mut role = Role::of(kind);
        let own = self
            .placeholders
            .get(&(kind.clone(), index.clone()))
            .cloned();
        let mut layers = vec![own];
        let mut part = self;
        loop {
            match &part.base {
                Base::None => break,
                Base::Master { title, body, other } => {
                    let style = match role {
                        Role::Title => title,
                        Role::Body => body,
                        _ => other,
                    };
                    layers.push(style.clone());
                    break;
                }
                Base::NotesMaster(style) => {
                    layers.push(style.clone());
                    break;
                }
                Base::Part(base) => {
                    let is_master = !matches!(base.base, Base::Part(_) | Base::None);
                    if is_master || role != Role::Body {
                        layers.push(base.by_role.get(&role).cloned().flatten());
                    } else if let Some((known, style)) = base.by_index.get(index) {
                        role = *known;
                        layers.push(style.clone());
                    }
                    part = base;
                }
            }
        }
        layers.reverse();
        ListStyle::new(layers)
    }

    /// The styles for the cells of the table in a frame.
    fn of_frame(&self, frame: &str) -> Vec<CellLayer<'_>> {
        let mut layers = match &self.base {
            // Okapi does not look at the cells of masters.
            Base::Master { other, .. } => return vec![CellLayer::Same(other.as_ref())],
            Base::NotesMaster(_) => return Vec::new(),
            Base::Part(base) => base.of_frame(frame),
            Base::None => Vec::new(),
        };
        layers.push(CellLayer::Own(self.cells.get(frame)));
        layers
    }
}

fn set<K: Eq + std::hash::Hash>(
    styles: &mut HashMap<K, Rc<Levels>>,
    key: K,
    style: &Option<Rc<Levels>>,
) {
    match style {
        Some(style) => styles.insert(key, Rc::clone(style)),
        None => styles.remove(&key),
    };
}

/// Goes through the shapes of a slide, a layout or a master along with the reader of its texts.
pub(crate) struct Shapes<'s> {
    options: ShapeOptions<'s>,
    /// The style for the current shape, or nothing outside of one.
    pub style: Option<ListStyle>,
    /// The type and the number of the current placeholder.
    placeholder: Option<(String, String)>,
    /// The styles that say its side.
    sides: OnceCell<ListStyle>,
    /// For each group around the current place, whether it is hidden.
    groups: Vec<bool>,
    in_group_properties: bool,
    in_shape: bool,
    in_properties: bool,
    is_placeholder: bool,
    is_hidden: bool,
    in_frame: bool,
    /// The styles for the cells of the current table, if its frame has an identifier.
    frame: Option<Vec<CellLayer<'s>>>,
    cell: u32,
}

/// How to go through shapes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShapeOptions<'s> {
    pub styles: &'s SlideStyles,
    /// The style for all text in the presentation.
    pub defaults: &'s ListStyle,
    pub skips_hidden: bool,
    /// Whether to leave out what is only there to say what goes into a shape.
    pub skips_placeholders: bool,
}

impl<'s> Shapes<'s> {
    pub fn new(options: ShapeOptions<'s>) -> Self {
        Self {
            options,
            style: None,
            placeholder: None,
            sides: OnceCell::new(),
            groups: Vec::new(),
            in_group_properties: false,
            in_shape: false,
            in_properties: false,
            is_placeholder: false,
            is_hidden: false,
            in_frame: false,
            frame: None,
            cell: 0,
        }
    }

    /// Whether the texts at the current place are left out.
    pub fn skips(&self) -> bool {
        self.options.skips_hidden && self.is_hidden
            || self.options.skips_placeholders && self.is_placeholder
    }

    /// The side of paragraphs of a level here that do not say it themselves.
    pub fn side_of(&self, level: u8) -> Side {
        let style = match &self.placeholder {
            Some(placeholder) => {
                let styles = self.options.styles;
                Some(self.sides.get_or_init(|| styles.sides_of(placeholder)))
            }
            None => self.style.as_ref(),
        };
        let side = style.map(|style| style.side_of(level));
        let defaults = self.options.defaults.side_of(level);
        side.unwrap_or_default().or(defaults)
    }

    /// Notes what the next token says. It is not in a paragraph.
    pub fn visit(&mut self, tokens: &Tokens<'_>, token: usize) -> Result<()> {
        match tokens.kind(token) {
            Kind::Start => self.start(tokens, token),
            Kind::End => {
                self.end(tokens.local(token));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn start(&mut self, tokens: &Tokens<'_>, token: usize) -> Result<()> {
        let styles = self.options.styles;
        match tokens.local(token) {
            "spTree" | "grpSp" | "lockedCanvas" => {
                let is_hidden = self.groups.last().is_some_and(|&is_hidden| is_hidden);
                self.groups.push(is_hidden);
            }
            "nvGrpSpPr" => self.in_group_properties = true,
            "sp" => self.in_shape = true,
            "graphicFrame" => self.in_frame = true,
            "cNvPr" => {
                let attribute = |name| tokens.attribute(token, Namespace::NONE, name);
                let id = attribute("id")?.unwrap_or_default();
                let hidden = attribute("hidden")?;
                self.is_hidden = hidden.is_some_and(|value| is_true(&value));
                if let Some(group) = self.groups.last_mut() {
                    if self.in_group_properties {
                        *group |= self.is_hidden;
                    }
                    self.is_hidden |= *group;
                }
                if self.in_shape {
                    self.style = Some(styles.of_shape(&id));
                }
                if self.in_frame {
                    self.frame = (!id.is_empty()).then(|| styles.of_frame(&id));
                }
            }
            "nvPr" => self.in_properties = self.in_shape,
            "ph" if self.in_properties => {
                self.is_placeholder = true;
                let (kind, index) = placeholder(tokens, token)?;
                self.placeholder = Some((kind.clone().into_owned(), index.clone().into_owned()));
                self.sides = OnceCell::new();
                self.style = Some(styles.of_placeholder((kind, index)));
            }
            "tc" => {
                if let Some(layers) = &self.frame {
                    self.cell += 1;
                    self.style = Some(ListStyle::new(layers.iter().map(|layer| match layer {
                        CellLayer::Same(style) => style.cloned(),
                        CellLayer::Own(styles) => styles.and_then(|s| s.get(&self.cell)).cloned(),
                    })));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, name: &str) {
        match name {
            "nvPr" => self.in_properties = false,
            "sp" => {
                self.in_shape = false;
                self.is_placeholder = false;
                self.placeholder = None;
                self.style = None;
            }
            "graphicFrame" => {
                self.in_frame = false;
                self.frame = None;
                self.cell = 0;
                self.style = None;
            }
            "nvGrpSpPr" => self.in_group_properties = false,
            "spTree" | "grpSp" | "lockedCanvas" => {
                self.groups.pop();
            }
            _ => {}
        }
    }
}
