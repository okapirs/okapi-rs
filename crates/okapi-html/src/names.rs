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
    /// What a name can begin with, by hash and length, and the longest name that this begins with.
    beginnings: HashMap<(u64, usize), Option<usize>>,
    base: u64,
}

impl Names {
    pub fn new<'t>(names: impl Iterator<Item = &'t str>) -> Self {
        // Nobody can prepare names that have the same hash.
        let base = RandomState::new().hash_one(0) % PRIME;
        let mut different = Vec::new();
        let mut numbers = HashMap::new();
        for name in names {
            let name = Plain::new(name).characters;
            let hash = name.iter().fold(0, |hash, &c| extend(hash, c, base));
            numbers.entry((hash, name.len())).or_insert_with(|| {
                different.push(name);
                different.len() - 1
            });
        }
        let mut beginnings = HashMap::new();
        for name in &different {
            let (mut hash, mut whole) = (0, None);
            for (index, &c) in name.iter().enumerate() {
                hash = extend(hash, c, base);
                whole = numbers.get(&(hash, index + 1)).copied().or(whole);
                beginnings.insert((hash, index + 1), whole);
            }
        }
        Self {
            names: different,
            beginnings,
            base,
        }
    }

    /// Where `text` has them and the number of each, in order. They can be in each other, but
    /// only the longest one is found at each place.
    pub fn find_in(&self, text: &str) -> Vec<(Range<usize>, usize)> {
        let longest = self.names.iter().map(Vec::len).max().unwrap_or_default();
        let Plain { characters, places } = Plain::new(text);
        // Those of all starts of the text, and what the first character of each part counts in
        // the hash of one that is this much longer.
        let mut hashes = vec![0];
        let mut powers = vec![1];
        for &c in &characters {
            hashes.push(extend(hashes[hashes.len() - 1], c, self.base));
        }
        for _ in 0..longest.min(characters.len()) {
            powers.push(multiply(powers[powers.len() - 1], self.base));
        }
        let number_at = |start: usize| {
            let hash_of = |length: usize| {
                let before = multiply(hashes[start], powers[length]);
                (hashes[start + length] + PRIME - before) % PRIME
            };
            // The longest part of the text that a name begins with.
            let (mut known, mut unknown) = (0, longest.min(characters.len() - start) + 1);
            while unknown - known > 1 {
                let middle = known.midpoint(unknown);
                match self.beginnings.contains_key(&(hash_of(middle), middle)) {
                    true => known = middle,
                    false => unknown = middle,
                }
            }
            let number = (*self.beginnings.get(&(hash_of(known), known))?)?;
            let name = &self.names[number];
            let end = start + name.len();
            let is_same = characters[start..end] == **name;
            is_same.then_some((places[start].start..places[end - 1].end, number))
        };
        let starts = characters
            .iter()
            .enumerate()
            .filter(|&(at, c)| matches!(c, '<' | '[') && characters.get(at + 1) != Some(&' '));
        starts.filter_map(|(start, _)| number_at(start)).collect()
    }
}

const PRIME: u64 = (1 << 61) - 1;

/// The hash of a text with the hash `before` and one more character.
fn extend(before: u64, c: char, base: u64) -> u64 {
    (multiply(before, base) + u64::from(c) + 1) % PRIME
}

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

    /// Names of many lengths, each of which could be anywhere.
    #[test]
    fn many_lengths_take_linear_time() {
        let names: Vec<_> = (0..1000)
            .map(|length| format!("<a {}>", "[]".repeat(length)))
            .collect();
        let names = Names::new(names.iter().map(String::as_str));
        let start = std::time::Instant::now();
        assert_eq!(names.find_in(&"[]".repeat(1_000_000)), []);
        assert_eq!(names.find_in(&"<a []".repeat(400_000)), []);
        assert!(start.elapsed().as_secs() < 20);
    }
}
