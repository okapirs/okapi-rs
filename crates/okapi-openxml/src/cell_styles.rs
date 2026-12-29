//! What the styles of cells mean for a translation.

use std::collections::HashMap;

use okapi_core::{FilterError, Pattern};

use crate::config::Selection;
use crate::dates::DateFormat;
use crate::document::malformed;
use crate::package::{Package, PackageError};
use crate::palette::{ColorAttributes, Palette};
use crate::xml::{attribute, nested_elements};

/// The styles to leave out by their names, or the only ones to translate.
#[derive(Debug, Clone, Default)]
pub(crate) struct StylePatterns {
    patterns: Vec<Pattern>,
    is_selection: bool,
}

impl StylePatterns {
    pub fn new(styles: &Selection) -> Result<Self, FilterError> {
        let (names, is_selection) = match styles {
            Selection::AllExcept(names) => (names, false),
            Selection::Only(names) => (names, true),
        };
        let patterns = names.iter().map(|name| Pattern::whole(name));
        Ok(Self {
            patterns: patterns.collect::<Result<_, _>>()?,
            is_selection,
        })
    }

    /// Whether they make no difference.
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty() && !self.is_selection
    }

    fn excludes(&self, name: &str) -> bool {
        self.patterns.iter().any(|pattern| pattern.is_match(name)) != self.is_selection
    }
}

/// The formats of cells, by their numbers.
#[derive(Debug, Default)]
pub(crate) struct CellStyles {
    formats: Vec<CellFormat>,
    /// What counts for a cell whose format is missing.
    missing: CellFormat,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CellFormat {
    /// Whether the name of the style or the background excludes the text.
    pub is_excluded: bool,
    /// Whether the color of the text does, unless the text has its own.
    pub is_text_excluded: bool,
    pub date: Option<DateFormat>,
}

/// A cell format as the file has it: the numbers of its parts.
#[derive(Default)]
struct Parts {
    number_format: u32,
    font: usize,
    fill: usize,
    style: u32,
}

/// Where in the file the reader is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    NumberFormats,
    Fonts,
    Fills,
    Formats,
    Styles,
    Colors,
    Other,
}

impl CellStyles {
    pub fn get(&self, format: u32) -> CellFormat {
        let format = self.formats.get(format as usize);
        format.copied().unwrap_or(self.missing)
    }

    /// Reads the styles and colors of a document. It can have none.
    pub fn read(
        package: &Package<'_>,
        patterns: &StylePatterns,
        excluded_colors: &[String],
    ) -> Result<(Self, Palette), PackageError> {
        let mut palette = Palette::default();
        let mut styles = Self {
            missing: CellFormat {
                is_excluded: patterns.excludes(""),
                ..CellFormat::default()
            },
            ..Self::default()
        };
        let relationships = package.relationships(package.main_part())?;
        let part = |kind| {
            let mut parts = relationships.of_type(package.namespace(), kind);
            let part = parts.next().map(|part| part.target.as_str());
            part.filter(|part| package.archive().find(part).is_some())
        };
        if let Some(theme) = part("/theme") {
            let xml = package.read(theme)?.text;
            let read = palette.read_theme(&xml);
            read.map_err(|error| malformed(theme, &xml, error))?;
        }
        let Some(part) = part("/styles") else {
            return Ok((styles, palette));
        };
        let xml = package.read(part)?.text;

        let mut section = Section::Other;
        let mut date_formats: HashMap<u32, Option<DateFormat>> = HashMap::new();
        let mut fonts: Vec<Option<ColorAttributes>> = Vec::new();
        let mut fills: Vec<Vec<ColorAttributes>> = Vec::new();
        let mut formats: Vec<Parts> = Vec::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        nested_elements(&xml, |tag, depth| {
            let name = tag.local_name();
            let number = |key| {
                let number = attribute(tag, key)?;
                Ok::<_, String>(number.and_then(|number| number.trim().parse::<u32>().ok()))
            };
            let color = || {
                let mut color = ColorAttributes::default();
                for attribute in tag.attributes().with_checks(false) {
                    let attribute = attribute.map_err(|error| error.to_string())?;
                    let key = str::from_utf8(attribute.key.as_ref()).unwrap_or_default();
                    color.add(key, &String::from_utf8_lossy(&attribute.value));
                }
                Ok::<_, String>(color)
            };
            // Any element can have an extension with others of the same names in it.
            if depth == 1 {
                section = match name.as_ref() {
                    b"numFmts" => Section::NumberFormats,
                    b"fonts" => Section::Fonts,
                    b"fills" => Section::Fills,
                    b"cellXfs" => Section::Formats,
                    b"cellStyles" => Section::Styles,
                    b"colors" => Section::Colors,
                    _ => Section::Other,
                };
            }
            match (section, name.as_ref()) {
                (Section::NumberFormats, b"numFmt") if depth == 2 => {
                    let code = attribute(tag, "formatCode")?.unwrap_or_default();
                    if let Some(number) = number("numFmtId")? {
                        date_formats.insert(number, DateFormat::of_code(&code));
                    }
                }
                (Section::Fonts, b"font") if depth == 2 => fonts.push(None),
                (Section::Fonts, b"color") if depth == 3 => {
                    if let Some(font) = fonts.last_mut() {
                        *font = Some(color()?);
                    }
                }
                (Section::Fills, b"fill") if depth == 2 => fills.push(Vec::new()),
                (Section::Fills, b"bgColor" | b"fgColor") if depth == 4 => {
                    if let Some(fill) = fills.last_mut() {
                        fill.push(color()?);
                    }
                }
                (Section::Formats, b"xf") if depth == 2 => formats.push(Parts {
                    number_format: number("numFmtId")?.unwrap_or(0),
                    font: number("fontId")?.unwrap_or(0) as usize,
                    fill: number("fillId")?.unwrap_or(0) as usize,
                    style: number("xfId")?.unwrap_or(0),
                }),
                (Section::Styles, b"cellStyle") if depth == 2 => {
                    let name = attribute(tag, "name")?.unwrap_or_default();
                    names.insert(number("xfId")?.unwrap_or(0), name);
                }
                (Section::Colors, b"rgbColor") if depth == 3 => {
                    palette.add_indexed(&attribute(tag, "rgb")?.unwrap_or_default());
                }
                _ => {}
            }
            Ok(())
        })
        .map_err(|error| malformed(part, &xml, error))?;

        // Thousands of formats can have the same parts.
        let is_excluded = |color: &ColorAttributes| {
            let mut colors = excluded_colors.iter();
            colors.any(|value| palette.is_color(color, value))
        };
        let fonts = fonts
            .iter()
            .map(|font| font.as_ref().is_some_and(is_excluded));
        let fonts: Vec<bool> = fonts.collect();
        let fills = fills.iter().map(|fill| fill.iter().any(is_excluded));
        let fills: Vec<bool> = fills.collect();
        let excluded_names: HashMap<u32, bool> = names
            .iter()
            .map(|(&number, name)| (number, patterns.excludes(name)))
            .collect();
        let has = |list: &[bool], number: usize| list.get(number).copied().unwrap_or(false);
        let formats = formats.iter().map(|format| {
            let by_name = excluded_names.get(&format.style).copied();
            let date = date_formats.get(&format.number_format).copied();
            CellFormat {
                is_excluded: by_name.unwrap_or(styles.missing.is_excluded)
                    || has(&fills, format.fill),
                is_text_excluded: has(&fonts, format.font),
                date: date.unwrap_or_else(|| DateFormat::built_in(format.number_format)),
            }
        });
        styles.formats = formats.collect();
        Ok((styles, palette))
    }
}
