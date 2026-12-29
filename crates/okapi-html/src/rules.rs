//! Decides what a tag means, given the rules for its element and the elements
//! around it.
//!
//! This follows Okapi closely, including how it treats end tags without a start
//! tag, because unit numbers depend on it.

use std::ops::{BitOr, BitOrAssign};

use crate::config::{Config, Dialect};

/// In the order in which an end tag is compared with open elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Inline,
    InlineExcluded,
    InlineIncluded,
    Excluded,
    Included,
    Group,
    TextUnit,
}

/// A set of rule kinds, each of which either applies or has a failed condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kinds(u32);

impl From<RuleKind> for Kinds {
    fn from(kind: RuleKind) -> Self {
        Self(1 << kind as u32)
    }
}

impl BitOr for Kinds {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for Kinds {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl Kinds {
    pub const PRESERVE_WHITESPACE: Self = Self(1 << 7);
    const FAILED: u32 = 8;

    pub fn contains(self, other: impl Into<Self>) -> bool {
        let other = other.into();
        self.0 & other.0 == other.0
    }

    /// The same kinds with failed conditions.
    pub fn failed(self) -> Self {
        Self(self.0 << Self::FAILED)
    }
}

/// What a tag means. An end tag has the rule of its start tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule<'a> {
    pub name: &'a str,
    /// Nothing if no rule fits.
    pub kind: Option<RuleKind>,
    /// Whether the conditions of the rule hold.
    pub applies: bool,
}

impl<'a> Rule<'a> {
    pub fn new(name: &'a str, kind: RuleKind) -> Self {
        Self {
            name,
            kind: Some(kind),
            applies: true,
        }
    }

    pub fn none(name: &'a str) -> Self {
        Self {
            name,
            kind: None,
            applies: true,
        }
    }

    /// Chooses among several rules for a start tag.
    pub fn for_start_tag(name: &'a str, kinds: Kinds) -> Self {
        use RuleKind::*;
        let inline_and = |kind: RuleKind| Kinds::from(Inline) | kind.into();
        let applying = [
            (inline_and(Included), InlineIncluded),
            (inline_and(Excluded), InlineExcluded),
            (Inline.into(), Inline),
            (Included.into(), Included),
            (Excluded.into(), Excluded),
            (Group.into(), Group),
            (TextUnit.into(), TextUnit),
        ];
        if let Some((_, kind)) = applying.iter().find(|(kinds_, _)| kinds.contains(*kinds_)) {
            return Self::new(name, *kind);
        }
        let failed = [
            Inline,
            InlineIncluded,
            InlineExcluded,
            Included,
            Excluded,
            Group,
            TextUnit,
        ];
        let failed = failed
            .into_iter()
            .find(|&kind| kinds.contains(Kinds::from(kind).failed()));
        match failed {
            Some(kind) => Self {
                applies: false,
                ..Self::new(name, kind)
            },
            None => Self::none(name),
        }
    }

    /// The kind, if the rule applies.
    pub fn effective(&self) -> Option<RuleKind> {
        self.kind.filter(|_| self.applies)
    }

    pub fn is_inline(&self) -> bool {
        use RuleKind::*;
        matches!(
            self.effective(),
            Some(Inline | InlineIncluded | InlineExcluded)
        )
    }
}

/// Open elements with a rule that includes or excludes content. Each entry knows
/// whether its content is excluded.
#[derive(Debug, Default)]
struct Exclusions<'a> {
    stack: Vec<(Rule<'a>, bool)>,
    by_default: bool,
}

impl<'a> Exclusions<'a> {
    fn active(&self) -> bool {
        self.stack
            .last()
            .map_or(self.by_default, |(_, excluded)| *excluded)
    }

    fn push(&mut self, rule: Rule<'a>) {
        let excluded = match rule.effective() {
            Some(RuleKind::Excluded | RuleKind::InlineExcluded) => true,
            Some(_) => false,
            None => self.active(),
        };
        self.stack.push((rule, excluded));
    }

    fn top(&self) -> Option<Rule<'a>> {
        self.stack.last().map(|(rule, _)| *rule)
    }
}

/// The open elements, a stack for each kind of rule.
#[derive(Debug)]
pub struct State<'a> {
    dialect: Dialect,
    well_formed: bool,
    exclude_by_default: bool,
    exclusions: Exclusions<'a>,
    inline_exclusions: Exclusions<'a>,
    inline: Vec<Rule<'a>>,
    groups: Vec<Rule<'a>>,
    units: Vec<Rule<'a>>,
    whitespace: Vec<(&'a str, bool)>,
}

impl<'a> State<'a> {
    pub fn new(config: &Config) -> Self {
        let exclude_by_default = config.exclude_by_default;
        Self {
            dialect: config.dialect,
            well_formed: config.well_formed,
            exclude_by_default,
            exclusions: Exclusions {
                by_default: exclude_by_default,
                ..Exclusions::default()
            },
            inline_exclusions: Exclusions::default(),
            inline: Vec::new(),
            groups: Vec::new(),
            units: Vec::new(),
            whitespace: vec![("", config.preserve_whitespace)],
        }
    }

    /// Whether nothing here is extracted.
    pub fn excluded(&self) -> bool {
        self.exclusions.active()
    }

    /// Whether everything here belongs to one inline code.
    pub fn inline_excluded(&self) -> bool {
        self.inline_exclusions.active()
    }

    pub fn preserves_whitespace(&self) -> bool {
        self.whitespace
            .last()
            .is_some_and(|(_, preserve)| *preserve)
    }

    pub fn preserve_whitespace(&mut self, element: &'a str, preserve: bool) {
        self.whitespace.push((element, preserve));
    }

    /// Enters an element. `forced` says that it has `translate="yes"`.
    pub fn open(&mut self, rule: Rule<'a>, forced: bool) {
        let Some(kind) = rule.kind else { return };
        match kind {
            RuleKind::Inline if self.dialect == Dialect::Xml => self.inline.push(rule),
            RuleKind::Inline => {
                let kind = match !self.inline_excluded() || forced {
                    true => RuleKind::InlineIncluded,
                    false => RuleKind::InlineExcluded,
                };
                self.inline_exclusions.push(Rule::new(rule.name, kind));
                self.inline.push(rule);
            }
            RuleKind::InlineExcluded | RuleKind::InlineIncluded => {
                self.inline_exclusions.push(rule);
            }
            RuleKind::Group => self.groups.push(rule),
            RuleKind::TextUnit => self.units.push(rule),
            RuleKind::Excluded | RuleKind::Included => self.exclusions.push(rule),
        }
        if self.exclude_by_default && lifts_default_exclusion(kind) {
            self.exclusions.push(Rule {
                kind: Some(RuleKind::Included),
                ..rule
            });
        }
    }

    /// The rule of the element that an end tag closes. Without a match this can be
    /// the rule of another element, or nothing in a well-formed document.
    pub fn rule_for_end_tag(&self, name: &'a str, kinds: Kinds) -> Option<Rule<'a>> {
        use RuleKind::*;
        let inline =
            kinds.contains(Inline) && (kinds.contains(Included) || kinds.contains(Excluded));
        let mut last = Some(Rule::none(name));
        for kind in [
            Inline,
            InlineExcluded,
            InlineIncluded,
            Excluded,
            Included,
            Group,
            TextUnit,
        ] {
            if !kinds.contains(kind) {
                continue;
            }
            last = match kind {
                Inline => self.inline.last().copied(),
                InlineExcluded | InlineIncluded => self.inline_exclusions.top(),
                Excluded | Included if inline => self.inline_exclusions.top(),
                Excluded | Included => self.exclusions.top(),
                Group => self.groups.last().copied(),
                TextUnit => self.units.last().copied(),
            };
            if last.is_some_and(|rule| rule.name.eq_ignore_ascii_case(name)) {
                return last;
            }
        }
        if last.is_some() || self.well_formed {
            return last;
        }
        // Only inline tags may be left without a partner.
        Some(match kinds.contains(Inline) {
            true => Rule::new(name, Inline),
            false => Rule::none(name),
        })
    }

    /// Leaves an element, given the rule its end tag got. `preserving` says that
    /// the element is one that preserves whitespace.
    pub fn close(&mut self, name: &str, mut rule: Option<Rule<'a>>, preserving: bool) {
        let is_inline = rule.is_some_and(|rule| rule.kind == Some(RuleKind::Inline));
        if is_inline && self.dialect == Dialect::Html {
            if self.inline_excluded() {
                rule = self.inline_exclusions.top();
            } else {
                self.inline_exclusions.stack.pop();
            }
            // Popped again below. Okapi does that too.
            self.inline.pop();
        }
        let Some(rule) = rule else { return };
        match rule.kind {
            Some(RuleKind::InlineExcluded | RuleKind::InlineIncluded) => {
                self.inline_exclusions.stack.pop();
            }
            Some(RuleKind::Inline) => {
                self.inline.pop();
            }
            Some(RuleKind::Group) => {
                self.groups.pop();
            }
            Some(RuleKind::Excluded | RuleKind::Included) => {
                self.exclusions.stack.pop();
            }
            Some(RuleKind::TextUnit) => {
                self.units.pop();
            }
            None => {}
        }
        if self.exclude_by_default && rule.kind.is_some_and(lifts_default_exclusion) {
            self.exclusions.stack.pop();
        }
        let closes =
            |(element, preserve): &(&str, bool)| *preserve && element.eq_ignore_ascii_case(name);
        if preserving && self.whitespace.last().is_some_and(closes) {
            self.whitespace.pop();
        }
    }
}

fn lifts_default_exclusion(kind: RuleKind) -> bool {
    matches!(
        kind,
        RuleKind::TextUnit | RuleKind::Inline | RuleKind::Group
    )
}
