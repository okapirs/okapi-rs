//! Dates and times, which are numbers in Excel documents.

use std::fmt::Write;

/// How a cell shows a number that is a date or a time, as far as it matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateFormat {
    /// One of the formats that all documents have, as a pattern where a letter stands for a
    /// part of the date. This is not the way that Excel writes the format.
    Pattern(&'static str),
    /// As in ISO 8601, since the formats of a document can have any form.
    Date,
    Time,
    DateTime,
}

impl DateFormat {
    /// The format with a number that has the same meaning in all documents.
    pub fn built_in(number: u32) -> Option<Self> {
        let pattern = match number {
            14 => "MM-dd-yy",
            15 => "d-MM-yy",
            16 => "d-MM",
            17 => "MM-yy",
            18 => "H:mm a",
            19 => "H:mm:ss a",
            20 => "H:mm",
            21 => "H:mm:ss",
            22 => "M/d/yy H:mm",
            45 => "mm:ss",
            47 => "mmss.S",
            _ => return None,
        };
        Some(Self::Pattern(pattern))
    }

    /// The format that a document writes as `code`.
    pub fn of_code(code: &str) -> Option<Self> {
        let codes = codes_in(code);
        let has = |names: &[&str]| names.iter().any(|name| codes.contains(name));
        match (has(&["d", "m", "yy"]), has(&["h", "m", "s"])) {
            (true, true) => Some(Self::DateTime),
            (true, false) => Some(Self::Date),
            (false, true) => Some(Self::Time),
            (false, false) => None,
        }
    }

    /// Writes a number of days, or returns nothing if that is not a date. The first day is in
    /// 1904 if `is_1904`, and in 1900 otherwise.
    pub fn write(self, days: &str, is_1904: bool) -> Option<String> {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        let number: f64 = days.trim().parse().ok()?;
        // Excel has no dates after the year 9999.
        if !(0.0..3_000_000.0).contains(&number) {
            return None;
        }
        let whole = number.trunc();
        // With one more digit first, as the number is not exact.
        let part = ((number - whole) * DAY as f64 * 10.0).round() / 10.0;
        let mut time = whole as i64 * DAY + (part + 0.5).floor() as i64;
        // The day 0 as the number of days after the first one of 1970.
        let start = match is_1904 {
            true => -24_107,
            false => {
                // Excel has a February 29 in 1900.
                if time > 59 * DAY {
                    time -= DAY;
                }
                -25_568
            }
        };
        let (year, month, day) = date_of(start + time.div_euclid(DAY));
        let time = time.rem_euclid(DAY);
        let (hour, minute) = (time / 3_600_000, time / 60_000 % 60);
        let (second, thousandth) = (time / 1000 % 60, time % 1000);
        let mut text = String::new();
        let mut write = |arguments: std::fmt::Arguments<'_>| {
            // This cannot fail.
            let _ = text.write_fmt(arguments);
        };
        if let Self::Pattern(pattern) = self {
            let mut rest = pattern;
            while let Some(letter) = rest.chars().next() {
                let length = rest.len() - rest.trim_start_matches(letter).len();
                let number = match letter {
                    'y' => year % 100,
                    'M' => month,
                    'd' => day,
                    'H' => hour,
                    'm' => minute,
                    's' => second,
                    'S' => thousandth / 100,
                    'a' => {
                        write(format_args!("{}", if hour < 12 { "AM" } else { "PM" }));
                        rest = &rest[length..];
                        continue;
                    }
                    other => {
                        write(format_args!("{other}"));
                        rest = &rest[length..];
                        continue;
                    }
                };
                write(format_args!("{number:0length$}"));
                rest = &rest[length..];
            }
            return Some(text);
        }
        if matches!(self, Self::Date | Self::DateTime) {
            write(format_args!("{year:04}-{month:02}-{day:02}"));
        }
        if self == Self::DateTime {
            write(format_args!("T"));
        }
        if matches!(self, Self::Time | Self::DateTime) {
            write(format_args!("{hour:02}:{minute:02}:{second:02}"));
            if thousandth > 0 {
                let part = format!("{thousandth:03}");
                write(format_args!(".{}", part.trim_end_matches('0')));
            }
        }
        Some(text)
    }
}

/// A format without its texts, colors and such. `[h]`, `[m]` and `[s]` stay.
fn codes_in(code: &str) -> String {
    let mut codes = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(character) = rest.chars().next() {
        rest = &rest[character.len_utf8()..];
        match character {
            '"' => rest = rest.split_once('"').map_or("", |(_, after)| after),
            // The next character is text, a width or one that fills the cell.
            '\\' | '_' | '*' => {
                let mut characters = rest.chars();
                characters.next();
                rest = characters.as_str();
            }
            '[' => {
                let (inside, after) = rest.split_once(']').unwrap_or((rest, ""));
                let is_duration = ["h", "m", "s"].iter().any(|name| {
                    !inside.is_empty() && inside.trim_matches(|c| name.contains(c)).is_empty()
                });
                if is_duration {
                    codes.push_str(inside);
                }
                rest = after;
            }
            other => codes.push(other),
        }
    }
    // The word for no format at all can stand next to texts.
    codes.replace("General", "")
}

/// The year, the month and the day that are some days after the first one of 1970.
fn date_of(days: i64) -> (i64, i64, i64) {
    // In years that begin with March, a leap day is the last one.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let first = (153 * month + 2) / 5;
    let (month, next) = match month {
        0..10 => (month + 3, 0),
        _ => (month - 9, 1),
    };
    (era * 400 + year + next, month, day - first + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_say_what_is_a_date() {
        use DateFormat::{Date, DateTime, Time};
        for (code, format) in [
            ("yyyy", Some(Date)),
            ("dd/yy", Some(Date)),
            // This can be a month or a minute.
            ("yyyy-mm-dd", Some(DateTime)),
            ("[h]:ss", Some(Time)),
            ("[hh]", Some(Time)),
            ("General", None),
            ("0.00", None),
            // Okapi takes all of these for dates.
            ("#,##0.00\\ \"zł\";[Red]\\-#,##0.00\\ \"zł\"", None),
            ("_d*m0\\s", None),
            ("[$USd-409]0", None),
            ("0 \"days", None),
            ("\\", None),
            ("[", None),
        ] {
            assert_eq!(DateFormat::of_code(code), format, "{code}");
        }
    }

    #[test]
    fn dates_are_numbers_of_days() {
        let iso = |number| DateFormat::DateTime.write(number, false).unwrap();
        for (number, expected) in [
            ("0", "1899-12-31T00:00:00"),
            ("1", "1900-01-01T00:00:00"),
            ("59", "1900-02-28T00:00:00"),
            ("60", "1900-02-28T00:00:00"),
            ("61", "1900-03-01T00:00:00"),
            ("36585", "2000-02-29T00:00:00"),
            ("43831.5", "2020-01-01T12:00:00"),
            (" 4.38315E4 ", "2020-01-01T12:00:00"),
            ("44196.999988425923", "2020-12-31T23:59:59"),
            ("44196.99999999999", "2021-01-01T00:00:00"),
            ("0.12345", "1899-12-31T02:57:46.08"),
            ("2958465", "9999-12-31T00:00:00"),
        ] {
            assert_eq!(iso(number), expected, "{number}");
        }
        let write = |format: DateFormat, number| format.write(number, true);
        assert_eq!(write(DateFormat::Date, "0").as_deref(), Some("1904-01-01"));
        assert_eq!(write(DateFormat::Time, "9.75").as_deref(), Some("18:00:00"));
        for number in ["-1", "x", "", "inf", "NaN", "1e300"] {
            assert_eq!(write(DateFormat::Date, number), None, "{number}");
        }
    }

    #[test]
    fn all_documents_have_some_formats() {
        for (number, expected) in [
            (14, "01-02-20"),
            (15, "2-01-20"),
            (16, "2-01"),
            (17, "01-20"),
            (18, "15:04 PM"),
            (19, "15:04:05 PM"),
            (20, "15:04"),
            (21, "15:04:05"),
            (22, "1/2/20 15:04"),
            (45, "04:05"),
            (47, "0405.6"),
        ] {
            let format = DateFormat::built_in(number).unwrap();
            let text = format.write("43832.62784259259", false);
            assert_eq!(text.as_deref(), Some(expected), "{number}");
        }
        assert_eq!(DateFormat::built_in(0), None);
        assert_eq!(DateFormat::built_in(46), None);
    }
}
