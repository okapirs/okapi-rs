//! Which characters unquoted words and numbers may use, as Okapi's grammar has it.

pub fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\r' | '\u{c}' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'
            ..='\u{200b}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

pub fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && in_ranges(DIGITS, c))
}

pub fn is_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '$' | '_') || (!c.is_ascii() && in_ranges(LETTERS, c))
}

fn in_ranges(ranges: &[(char, char)], c: char) -> bool {
    ranges
        .iter()
        .any(|&(first, last)| (first..=last).contains(&c))
}

/// Decimal digits outside ASCII.
#[rustfmt::skip]
const DIGITS: &[(char, char)] = &[
    ('\u{0660}', '\u{0669}'), ('\u{06f0}', '\u{06f9}'), ('\u{07c0}', '\u{07c9}'), ('\u{0966}', '\u{096f}'),
    ('\u{09e6}', '\u{09ef}'), ('\u{0a66}', '\u{0a6f}'), ('\u{0ae6}', '\u{0aef}'), ('\u{0b66}', '\u{0b6f}'),
    ('\u{0be6}', '\u{0bef}'), ('\u{0c66}', '\u{0c6f}'), ('\u{0ce6}', '\u{0cef}'), ('\u{0d66}', '\u{0d6f}'),
    ('\u{0e50}', '\u{0e59}'), ('\u{0ed0}', '\u{0ed9}'), ('\u{0f20}', '\u{0f29}'), ('\u{1040}', '\u{1049}'),
    ('\u{1090}', '\u{1099}'), ('\u{1369}', '\u{1371}'), ('\u{17e0}', '\u{17e9}'), ('\u{1810}', '\u{1819}'),
    ('\u{1946}', '\u{194f}'), ('\u{19d0}', '\u{19d9}'), ('\u{1a80}', '\u{1a89}'), ('\u{1a90}', '\u{1a99}'),
    ('\u{1b50}', '\u{1b59}'), ('\u{1bb0}', '\u{1bb9}'), ('\u{1c40}', '\u{1c49}'), ('\u{1c50}', '\u{1c59}'),
    ('\u{a620}', '\u{a629}'), ('\u{a8d0}', '\u{a8d9}'), ('\u{a8e0}', '\u{a8e9}'), ('\u{a900}', '\u{a909}'),
    ('\u{a9d0}', '\u{a9d9}'), ('\u{aa50}', '\u{aa59}'), ('\u{abf0}', '\u{abf9}'), ('\u{ff10}', '\u{ff19}'),
];

/// Letters outside ASCII.
#[rustfmt::skip]
const LETTERS: &[(char, char)] = &[
    ('\u{00aa}', '\u{00ad}'), ('\u{00b5}', '\u{00b6}'), ('\u{00ba}', '\u{00bb}'), ('\u{00c0}', '\u{00d6}'),
    ('\u{00d8}', '\u{00f6}'), ('\u{00f8}', '\u{00ff}'), ('\u{0100}', '\u{1fff}'), ('\u{3040}', '\u{318f}'),
    ('\u{3300}', '\u{337f}'), ('\u{3400}', '\u{3d2d}'), ('\u{4e00}', '\u{9fff}'), ('\u{f900}', '\u{faff}'),
    ('\u{fb00}', '\u{fb06}'), ('\u{fb13}', '\u{fb17}'), ('\u{fb1f}', '\u{fb28}'), ('\u{fb2a}', '\u{fb36}'),
    ('\u{fb38}', '\u{fb3e}'), ('\u{fb40}', '\u{fb41}'), ('\u{fb43}', '\u{fb44}'), ('\u{fb46}', '\u{fb4f}'),
    ('\u{fb50}', '\u{fdd7}'), ('\u{fdf0}', '\u{fdfd}'), ('\u{fe70}', '\u{fefc}'), ('\u{ff1f}', '\u{ff3a}'),
    ('\u{ff3f}', '\u{ff5e}'), ('\u{ff61}', '\u{ffbe}'), ('\u{ffc2}', '\u{ffc7}'), ('\u{ffca}', '\u{ffcf}'),
    ('\u{ffd2}', '\u{ffd7}'), ('\u{ffda}', '\u{ffdc}'),
];
