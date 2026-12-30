//! Finds known tags and marks in a text that a subfilter has written.
//!
//! A subfilter can write a tag that it took for text with references for any of its characters,
//! or the other way round, and with a single space for more whitespace. So the text cannot be
//! parsed. It is searched for the tags instead, with characters for all references.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;

use crate::parser::is_whitespace;
use crate::reference::{self, Reference};

/// More than the characters of any reference that is worth reading.
const LONGEST_REFERENCE: usize = 20;

/// Text without references and more than one space in a row.
struct Plain {
    characters: Vec<char>,
    /// Where each of them is in the original text.
    places: Vec<Range<usize>>,
}

impl Plain {
    fn new(text: &str) -> Self {
        let mut plain = Self {
            characters: Vec::with_capacity(text.len()),
            places: Vec::with_capacity(text.len()),
        };
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            let start = at;
            at += c.len_utf8();
            let reference = match c {
                '&' => read(text, start),
                _ => None,
            };
            let c = match reference {
                Some((end, c)) => {
                    at = end;
                    c
                }
                None => c,
            };
            plain.push(c, start..at);
        }
        plain
    }

    fn push(&mut self, c: char, place: Range<usize>) {
        let c = if is_whitespace(c) { ' ' } else { c };
        if c == ' ' && self.characters.last() == Some(&' ') {
            return;
        }
        self.characters.push(c);
        self.places.push(place);
        if c != ';' {
            return;
        }
        // What was a reference to an ampersand can begin another one.
        let mut last = self.characters.iter().rev().take(LONGEST_REFERENCE);
        let Some(length) = last.position(|&c| c == '&') else {
            return;
        };
        let first = self.characters.len() - 1 - length;
        let reference: String = self.characters[first..].iter().collect();
        if let Some((end, c)) = read(&reference, 0)
            && end == reference.len()
        {
            let place = self.places[first].start..self.places[self.places.len() - 1].end;
            self.characters.truncate(first);
            self.places.truncate(first);
            self.push(c, place);
        }
    }
}

/// The end of the reference at `at` and its character.
fn read(text: &str, at: usize) -> Option<(usize, char)> {
    match reference::read(text, at, false)? {
        Reference {
            end,
            character: Some(c),
        } => Some((end, c)),
        _ => None,
    }
}

/// Tags and marks to look for. Those that differ only in what a subfilter can change are the
/// same.
pub struct Names {
    names: Vec<Vec<char>>,
    /// By hash and length.
    numbers: HashMap<(u64, usize), usize>,
    /// Their lengths, the longest first.
    lengths: Vec<usize>,
    base: u64,
}

impl Names {
    pub fn new<'t>(names: impl Iterator<Item = &'t str>) -> Self {
        let mut new = Self {
            names: Vec::new(),
            numbers: HashMap::new(),
            lengths: Vec::new(),
            // Nobody can prepare names that have the same hash.
            base: RandomState::new().hash_one(0) % PRIME,
        };
        for name in names {
            let name = Plain::new(name).characters;
            let hash = name.iter().fold(0, |hash, &c| new.hash(hash, c));
            let length = name.len();
            new.numbers.entry((hash, length)).or_insert_with(|| {
                new.names.push(name);
                new.lengths.push(length);
                new.names.len() - 1
            });
        }
        new.lengths.sort_unstable_by(|a, b| b.cmp(a));
        new.lengths.dedup();
        new
    }

    fn hash(&self, before: u64, c: char) -> u64 {
        (multiply(before, self.base) + u64::from(c) + 1) % PRIME
    }

    /// Where `text` has them and the number of each, in order. They can be in each other, but
    /// only the longest one is found at each place.
    pub fn find_in(&self, text: &str) -> Vec<(Range<usize>, usize)> {
        let Some(&longest) = self.lengths.first() else {
            return Vec::new();
        };
        let Plain { characters, places } = Plain::new(text);
        // Those of all starts of the text, and what the first character of each part counts in
        // the hash of one that is this much longer.
        let mut hashes = vec![0];
        let mut powers = vec![1];
        for &c in &characters {
            hashes.push(self.hash(hashes[hashes.len() - 1], c));
        }
        for _ in 0..longest.min(characters.len()) {
            powers.push(multiply(powers[powers.len() - 1], self.base));
        }
        let number_at = |start: usize| {
            let lengths = self.lengths.iter().copied();
            lengths
                // Each has one of these at its end, which is faster to see than its hash.
                .filter(|length| matches!(characters.get(start + length - 1), Some('>' | ']')))
                .find_map(|length| {
                    let before = multiply(hashes[start], powers[length]);
                    let hash = (hashes[start + length] + PRIME - before) % PRIME;
                    let number = *self.numbers.get(&(hash, length))?;
                    let is_same = self.names[number] == characters[start..start + length];
                    is_same.then_some((places[start].start..places[start + length - 1].end, number))
                })
        };
        let starts = characters
            .iter()
            .enumerate()
            .filter(|&(at, c)| matches!(c, '<' | '[') && characters.get(at + 1) != Some(&' '));
        starts.filter_map(|(start, _)| number_at(start)).collect()
    }
}

const PRIME: u64 = (1 << 61) - 1;

fn multiply(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b) % u128::from(PRIME);
    u64::try_from(product).expect("it is less than the prime")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'t>(names: &[&str], text: &'t str) -> Vec<(&'t str, usize)> {
        let found = Names::new(names.iter().copied()).find_in(text);
        found.into_iter().map(|(at, n)| (&text[at], n)).collect()
    }

    #[test]
    fn plain() {
        let plain = |text| Plain::new(text).characters.into_iter().collect::<String>();
        assert_eq!(plain("a \n b&#32; c&amp;#10;d"), "a b c d");
        assert_eq!(
            plain("&lt;&amp;lt;&amp;amp;lt;&#38;lt;&#38;#38;lt;"),
            "<<<<<"
        );
        assert_eq!(plain("&#38;&#108;&#116;;"), "<");
        assert_eq!(plain("&amp;&amp;copy;&amp;nothing;"), "&©&nothing;");
        assert_eq!(plain("& &;; lt;"), "& &;; lt;");
    }

    #[test]
    fn in_any_writing() {
        let names = ["<a b='&apos;&gt; c'/>", "[#$tu2]", "</a>"];
        let text = "&lt;a b=&#39;&amp;#39;>\nc&#39;/> [#$tu2]</a>< /a></a >[#$tu22]";
        let expected = [
            ("&lt;a b=&#39;&amp;#39;>\nc&#39;/>", 0),
            ("[#$tu2]", 1),
            ("</a>", 2),
        ];
        assert_eq!(found(&names, text), expected);
    }

    #[test]
    fn in_each_other() {
        let names = ["<a b='<c>'>", "<c>", "<a b=''>", "<a b='&apos;>'/>"];
        let text = "<a b='&lt;c>'><a b=''><a b=\"''>'/><a b='&apos;>'/>";
        let numbers: Vec<_> = found(&names, text).into_iter().map(|(_, n)| n).collect();
        assert_eq!(numbers, [0, 1, 2, 3]);
    }
}
