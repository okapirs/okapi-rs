//! The colors of an Excel document, which can be written in several ways.

use crate::colors;
use crate::xml::{XmlError, attribute, elements};

/// The colors that a document can refer to by number.
#[derive(Debug, Default)]
pub(crate) struct Palette {
    /// Those of the theme, in the order of Excel, which is not that of the file.
    theme: [Option<Rgb>; THEME.len()],
    /// Those that take the place of the usual ones.
    indexed: Vec<Option<Rgb>>,
}

type Rgb = [u8; 3];

/// The names of the colors of a theme, by their numbers in Excel.
const THEME: [&str; 12] = [
    "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];

/// The colors with a number from 8 on. Those before are the same as the first eight here.
const INDEXED: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000,
    0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366,
    0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00,
    0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900,
    0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366,
    0x333399, 0x333333,
];

impl Palette {
    /// Reads the colors in the part with a theme.
    pub fn read_theme(&mut self, xml: &str) -> Result<(), XmlError> {
        let mut place = None;
        elements(xml, |tag| {
            let name = tag.local_name();
            let name = name.as_ref();
            if let Some(found) = THEME.iter().position(|known| known.as_bytes() == name) {
                place = Some(found);
                return Ok(());
            }
            let color = match name {
                b"srgbClr" => attribute(tag, "val")?,
                b"sysClr" => attribute(tag, "lastClr")?,
                b"prstClr" => attribute(tag, "val")?
                    .and_then(|name| colors::named(&name))
                    .map(str::to_owned),
                // The colors of shapes and such come after these.
                b"fontScheme" | b"fmtScheme" => {
                    place = None;
                    return Ok(());
                }
                _ => return Ok(()),
            };
            if let Some(place) = place.take() {
                self.theme[place] = color.and_then(|color| hexadecimal(&color));
            }
            Ok(())
        })
    }

    /// Adds a color to the list of those that take the place of the usual ones.
    pub fn add_indexed(&mut self, color: &str) {
        self.indexed.push(hexadecimal(color));
    }

    /// Whether an option that names a color `value` means the one that the attributes of an
    /// element give.
    pub fn is_color(&self, color: &ColorAttributes, value: &str) -> bool {
        let color = self.color(color);
        color.is_some_and(|color| colors::is_text_color(&color, value))
    }

    /// The color in hexadecimal, or nothing if that depends on the system.
    fn color(&self, color: &ColorAttributes) -> Option<String> {
        let base = match &color.base {
            Base::None => None,
            Base::Rgb(color) => hexadecimal(color),
            Base::Theme(number) => *self.theme.get(*number as usize)?,
            Base::Indexed(number) => {
                let number = *number as usize;
                match self.indexed.get(number) {
                    Some(color) => *color,
                    None => {
                        let number = number.checked_sub(8).unwrap_or(number);
                        INDEXED.get(number).map(|&color| rgb(color))
                    }
                }
            }
        };
        let [red, green, blue] = tinted(base?, color.tint);
        Some(format!("{red:02X}{green:02X}{blue:02X}"))
    }
}

/// What the attributes of a color say.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ColorAttributes {
    base: Base,
    tint: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
enum Base {
    /// The program decides.
    #[default]
    None,
    Rgb(String),
    Theme(u32),
    Indexed(u32),
}

impl ColorAttributes {
    /// Adds an attribute. If there are several colors, the last one counts.
    pub fn add(&mut self, name: &str, value: &str) {
        let number = || value.trim().parse();
        match name {
            "rgb" => self.base = Base::Rgb(value.to_owned()),
            "theme" => self.base = number().map_or(Base::None, Base::Theme),
            "indexed" => self.base = number().map_or(Base::None, Base::Indexed),
            "tint" => self.tint = value.trim().parse().unwrap_or(0.0),
            _ => {}
        }
    }

    /// The same in one text, which [`Self::parse`] reads.
    pub fn to_text(&self) -> String {
        let tint = self.tint;
        match &self.base {
            Base::None => String::new(),
            Base::Rgb(color) => format!("tint={tint} rgb={color}"),
            Base::Theme(number) => format!("tint={tint} theme={number}"),
            Base::Indexed(number) => format!("tint={tint} indexed={number}"),
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut color = Self::default();
        for (name, value) in text.splitn(2, ' ').filter_map(|part| part.split_once('=')) {
            color.add(name, value);
        }
        color
    }
}

/// The color that six hexadecimal digits stand for, or eight, where the first two say how
/// transparent it is. Excel does not look at those, and some programs write zeros there.
fn hexadecimal(text: &str) -> Option<Rgb> {
    let digits = match text.len() {
        8 => text.get(2..)?,
        _ => text,
    };
    let is_hexadecimal = digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    let number = u32::from_str_radix(digits, 16).ok();
    number.filter(|_| is_hexadecimal).map(rgb)
}

fn rgb(number: u32) -> Rgb {
    let [_, red, green, blue] = number.to_be_bytes();
    [red, green, blue]
}

/// Makes a color darker if `tint` is less than zero, and lighter if it is more. The values in
/// between are rounded as in Okapi.
fn tinted(color: Rgb, tint: f64) -> Rgb {
    if tint == 0.0 || !tint.is_finite() {
        return color;
    }
    // Java makes zero of what is no number. That is the case for shades of gray.
    let round = |value: f64, scale: f64| match value.is_nan() {
        true => 0.0,
        false => (value * scale + 0.5).floor() / scale,
    };
    let fine = |value| round(value, 100_000.0);
    let [red, green, blue] = color.map(|channel| fine(f64::from(channel) / 255.0));
    let (least, most) = (red.min(green).min(blue), red.max(green).max(blue));
    let range = most - least;
    let hue = if most == 0.0 {
        0.0
    } else if red == most {
        (green - blue) / range + if green < blue { 6.0 } else { 0.0 }
    } else if green == most {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    let hue = round(hue * 60.0, 60_000.0);
    let luminance = (least + most) / 2.0;
    let saturation = fine(range / (1.0 - (2.0 * luminance - 1.0).abs()));
    let luminance = fine(luminance);
    let luminance = fine(match tint < 0.0 {
        true => luminance * (1.0 + tint),
        false => luminance * (1.0 - tint) + tint,
    });
    let strength = saturation * luminance.min(1.0 - luminance);
    [0.0, 8.0, 4.0].map(|place| {
        let place = (place + hue / 30.0) % 12.0;
        let part = (place - 3.0).min(9.0 - place).min(1.0);
        let channel = luminance - strength * part.max(-1.0);
        // A number outside of the range becomes the nearest one.
        round(channel * 255.0, 1.0) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(palette: &Palette, attributes: &str) -> Option<String> {
        let mut color = ColorAttributes::default();
        for (name, value) in attributes
            .split(' ')
            .filter_map(|part| part.split_once('='))
        {
            color.add(name, value);
        }
        assert_eq!(
            ColorAttributes::parse(&color.to_text()),
            match color.base {
                Base::None => ColorAttributes::default(),
                _ => color.clone(),
            }
        );
        palette.color(&color)
    }

    #[test]
    fn colors_are_those_of_excel() {
        let mut palette = Palette::default();
        let theme = concat!(
            "<a:theme xmlns:a='a'><a:themeElements><a:clrScheme name='x'>",
            "<a:dk1><a:sysClr val='windowText' lastClr='010101'/></a:dk1>",
            "<a:lt1><a:sysClr val='window' lastClr='FEFEFE'/></a:lt1>",
            "<a:dk2><a:srgbClr val='1F497D'/></a:dk2><a:lt2><a:prstClr val='red'/></a:lt2>",
            "<a:accent1><a:srgbClr val='4F81BD'/></a:accent1>",
            "</a:clrScheme><a:fontScheme/><a:fmtScheme><a:srgbClr val='000000'/></a:fmtScheme>",
            "</a:themeElements></a:theme>",
        );
        palette.read_theme(theme).unwrap();
        for (attributes, expected) in [
            ("theme=0", "FEFEFE"),
            ("theme=1", "010101"),
            ("theme=2", "FF0000"),
            ("theme=3", "1F497D"),
            ("theme=4", "4F81BD"),
            // The shades that Excel offers for this color. Its own numbers can differ by two.
            ("theme=4 tint=0.79998168889431442", "DCE6F2"),
            ("theme=4 tint=0.59999389629810485", "B9CDE5"),
            ("theme=4 tint=0.39997558519241921", "95B3D7"),
            ("theme=4 tint=-0.249977111117893", "376092"),
            ("theme=4 tint=-0.499984740745262", "254061"),
            ("rgb=FFFFC000", "FFC000"),
            ("rgb=00ff0000", "FF0000"),
            ("rgb=FF0000", "FF0000"),
            ("rgb=FFFFFFFF tint=-0.5", "808080"),
            ("rgb=FF000000 tint=0.5", "808080"),
            ("indexed=2", "FF0000"),
            ("indexed=10", "FF0000"),
            ("indexed=63", "333333"),
        ] {
            let found = color(&palette, attributes);
            assert_eq!(found.as_deref(), Some(expected), "{attributes}");
        }
        for attributes in [
            "",
            "auto=1",
            "indexed=64",
            "indexed=81",
            "theme=5",
            "theme=12",
            "rgb=red",
            "rgb=é0é00",
            "theme=x",
            "tint=0.5",
            "indexed=4294967295",
        ] {
            assert_eq!(color(&palette, attributes), None, "{attributes}");
        }
        palette.add_indexed("00123456");
        assert_eq!(color(&palette, "indexed=0").as_deref(), Some("123456"));
        assert_eq!(color(&palette, "indexed=8").as_deref(), Some("000000"));
    }

    #[test]
    fn options_name_colors_in_several_ways() {
        let palette = Palette::default();
        let mut color = ColorAttributes::default();
        color.add("rgb", "FFFF0000");
        for (value, is_same) in [
            ("FF0000", true),
            ("Red", true),
            ("red", true),
            ("RED", true),
            ("ff0000", false),
            ("Blue", false),
        ] {
            assert_eq!(palette.is_color(&color, value), is_same, "{value}");
        }
    }
}
