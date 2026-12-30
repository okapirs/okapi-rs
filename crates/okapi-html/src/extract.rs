//! Goes through a document and sends what is translatable to the builder.
//!
//! The steps are those of Okapi's `AbstractMarkupFilter` and `HtmlFilter`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use okapi_core::{
    CodeKind, Event, Filter, FilterError, Place, PropertyKind, ResourceId, Section, SectionParent,
    Site,
};

use crate::builder::{AttributeUnit, Builder};
use crate::config::{AttributeAction, AttributeRule, Condition, Config, Dialect, ElementRule};
use crate::parser::{Attribute, Parser, Tag, TagKind, Token, is_whitespace};
use crate::rules::{Kinds, Rule, RuleKind, State};
use crate::tag::{Shown, ShownAttribute, StartTag, decode};
use crate::text::Tags;
use crate::{elements, embed};

const XHTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

/// The filters for documents inside this one, if there are any.
#[derive(Clone, Copy, Default)]
pub struct Subfilters<'f> {
    pub cdata: Option<&'f dyn Filter>,
    /// For the text of units, and for attributes.
    pub text: Option<&'f dyn Filter>,
}

pub fn extract<'a>(
    config: &Config,
    subfilters: Subfilters<'_>,
    section: Option<Section>,
    input: &'a str,
    sink: &mut dyn FnMut(Event<'a>),
) -> Result<(), FilterError> {
    let mut extractor = Extractor {
        config,
        subfilters,
        input,
        state: State::new(config),
        builder: Builder::new(input, section, config.code_finder.as_ref(), sink),
        elements: HashMap::new(),
        element_list: Vec::new(),
        attributes: HashMap::new(),
        whitespace: None,
        name: None,
        whitespace_rules: config
            .attributes
            .iter()
            .any(|rule| rule.preserve.is_some() || rule.collapse.is_some()),
        lacks_encoding: config.tidy
            && config.declare_encoding
            && crate::declared_encoding(input.as_bytes()).is_none(),
        error: None,
    };
    if config.dialect == Dialect::Xml {
        extractor.builder.tags = Some(Tags::default());
    }
    let mut parser = Parser::new(input)
        .for_xml(config.dialect == Dialect::Xml)
        .with_marks(section.is_some());
    while let Some(token) = parser.next() {
        extractor.token(token, &parser.attributes);
        if let Some(error) = extractor.error {
            return Err(error);
        }
    }
    extractor.finish();
    Ok(())
}

struct Extractor<'f, 'a> {
    config: &'f Config,
    subfilters: Subfilters<'f>,
    input: &'a str,
    state: State<'a>,
    builder: Builder<'f, 'a>,
    /// The rules for each element name, as written in the document.
    elements: HashMap<&'a str, usize>,
    element_list: Vec<Element<'f>>,
    attributes: HashMap<&'a str, Vec<&'f AttributeRule>>,
    /// Whitespace that waits for what comes next.
    whitespace: Option<Whitespace>,
    /// From the identifier of the last start tag, for the unit that starts next.
    name: Option<Cow<'a, str>>,
    /// Whether attributes can turn whitespace on and off.
    whitespace_rules: bool,
    /// Whether Okapi would still insert a `<meta>` naming the encoding.
    lacks_encoding: bool,
    /// From a subfilter.
    error: Option<FilterError>,
}

struct Whitespace {
    span: Range<usize>,
    /// Set if it was written as a character reference.
    character: Option<char>,
}

/// The rules for one element.
struct Element<'f> {
    /// In lower case.
    name: String,
    rules: Vec<&'f ElementRule>,
    element_type: Option<&'f str>,
    /// All kinds of rules, whether their conditions hold or not.
    kinds: Kinds,
    void: bool,
}

/// An attribute that needs more than copying.
struct Special {
    /// Among the attributes of the tag.
    index: usize,
    action: AttributeAction,
    shown: ShownAttribute,
}

impl<'f, 'a> Extractor<'f, 'a> {
    fn token(&mut self, token: Token<'a>, attributes: &[Attribute]) {
        match token {
            Token::Text(span) => {
                self.builder.position = span.end;
                self.prepare(true);
                self.text(span);
            }
            Token::Reference(span, character) => {
                self.builder.position = span.end;
                self.prepare(true);
                self.reference(span, character);
            }
            Token::Tag(tag) => {
                self.builder.position = tag.end;
                match tag.kind {
                    TagKind::Start => {
                        if let Some(tags) = &mut self.builder.tags {
                            match tag.is_self_closing(self.input) {
                                true => tags.empty(tag.start),
                                false => tags.start(tag.name, tag.start),
                            }
                        }
                        let start_tag = StartTag::new(self.input, tag, attributes);
                        self.start_tag(start_tag);
                    }
                    TagKind::End => {
                        if let Some(tags) = &mut self.builder.tags {
                            tags.end(tag.name, tag.start);
                        }
                        self.end_tag(tag);
                    }
                    _ => self.special_tag(tag),
                }
            }
        }
    }

    fn finish(mut self) {
        if let Some(whitespace) = self.whitespace.take() {
            if self.state.inline_excluded() {
                let shown = &self.input[whitespace.span.clone()];
                self.builder.protect(whitespace.span, shown.into());
            } else if self.builder.in_unit() {
                self.add_whitespace(whitespace);
            } else {
                self.builder.add_to_part();
            }
        }
        if self.builder.in_unit() {
            self.builder.end_protected();
        }
        self.builder.finish();
    }

    /// Finishes what depended on the next token, now that it is here.
    fn prepare(&mut self, inline: bool) {
        if !self.state.inline_excluded() {
            self.builder.end_protected();
        }
        let Some(whitespace) = self.whitespace.take() else {
            return;
        };
        if self.state.inline_excluded() {
            let shown = &self.input[whitespace.span.clone()];
            self.builder.protect(whitespace.span, shown.into());
        } else if self.builder.in_unit() {
            self.add_whitespace(whitespace);
        } else if inline && !self.state.excluded() {
            self.start_unit(false, whitespace.span.start);
            self.add_whitespace(whitespace);
        } else {
            self.builder.add_to_part();
        }
    }

    fn add_whitespace(&mut self, Whitespace { span, character }: Whitespace) {
        match character {
            Some(_) => self.builder.reference(span, character),
            None => self.builder.text(span),
        }
    }

    /// Starts a unit with the name that the last start tag gave.
    fn start_unit(&mut self, has_tag: bool, start: usize) {
        let preserve = self.state.preserves_whitespace();
        self.builder.start_unit(has_tag, start, preserve);
        self.builder.name_unit(self.name.take());
    }

    fn text(&mut self, span: Range<usize>) {
        if self.skip_text(&span) {
            return;
        }
        if self.input[span.clone()].chars().all(is_whitespace) {
            self.whitespace = Some(Whitespace {
                span,
                character: None,
            });
            return;
        }
        if !self.builder.in_unit() {
            self.start_unit(false, span.start);
        }
        self.builder.text(span);
    }

    fn reference(&mut self, span: Range<usize>, character: Option<char>) {
        if self.config.preserve_references {
            return self.text(span);
        }
        if self.skip_text(&span) {
            return;
        }
        if character.is_some_and(is_whitespace) {
            self.whitespace = Some(Whitespace { span, character });
            return;
        }
        if !self.builder.in_unit() {
            self.start_unit(false, span.start);
        }
        self.builder.reference(span, character);
    }

    /// Handles text that is not to be translated.
    fn skip_text(&mut self, span: &Range<usize>) -> bool {
        if self.state.excluded() {
            self.builder.add_to_part();
            return true;
        }
        if self.state.inline_excluded() {
            let shown = &self.input[span.clone()];
            self.builder.protect(span.clone(), shown.into());
            return true;
        }
        false
    }

    // Rules

    fn element(&mut self, name: &'a str) -> usize {
        if let Some(&element) = self.elements.get(name) {
            return element;
        }
        let lower = name.to_lowercase();
        let rules: Vec<_> = self.config.elements.matching(&lower).collect();
        self.element_list.push(Element {
            element_type: rules.iter().find_map(|rule| rule.element_type.as_deref()),
            kinds: rules
                .iter()
                .fold(Kinds::default(), |kinds, rule| kinds | rule.kinds),
            rules,
            void: elements::is_void(&lower),
            name: lower,
        });
        let element = self.element_list.len() - 1;
        self.elements.insert(name, element);
        element
    }

    /// The type of a unit or code made from an element.
    fn element_type(&self, element: usize, name: &'a str) -> Cow<'a, str> {
        let element = &self.element_list[element];
        match element.element_type {
            Some(element_type) => Cow::Owned(element_type.to_owned()),
            None if element.name == name => Cow::Borrowed(name),
            None => Cow::Owned(element.name.clone()),
        }
    }

    /// The kinds of rules for a start tag, given its attributes.
    fn kinds(&self, element: usize, value: impl Fn(&str) -> Option<Cow<'a, str>>) -> Kinds {
        let rules = self.element_list[element].rules.iter();
        rules.fold(Kinds::default(), |kinds, rule| {
            let applies = rule
                .condition
                .as_ref()
                .is_none_or(|condition| condition.holds(value(&condition.attribute).as_deref()));
            kinds
                | match applies {
                    true => rule.kinds,
                    false => rule.kinds.failed(),
                }
        })
    }

    /// What to do with an attribute.
    fn action(
        &mut self,
        element: usize,
        name: &'a str,
        value: impl Fn(&str) -> Option<Cow<'a, str>>,
    ) -> Option<AttributeAction> {
        let holds = |condition: &Condition| condition.holds(value(&condition.attribute).as_deref());
        let config = self.config;
        let rules = self
            .attributes
            .entry(name)
            .or_insert_with(|| config.attributes.matching(&name.to_lowercase()).collect());
        let element = &self.element_list[element];
        let mut action = None;
        let mut whitespace = false;
        let mut consider = |other: AttributeAction| {
            if action.is_none_or(|action| other < action) {
                action = Some(other);
            }
        };
        for rule in rules {
            if rule.condition.as_ref().is_none_or(holds) && rule.scope.includes(&element.name) {
                rule.actions.iter().copied().for_each(&mut consider);
                whitespace |= rule.preserve.as_ref().is_some_and(holds);
            }
        }
        for attribute in element.rules.iter().flat_map(|rule| &rule.attributes) {
            if attribute.name.eq_ignore_ascii_case(name)
                && (attribute.conditions.is_empty() || attribute.conditions.iter().any(holds))
            {
                consider(attribute.action);
            }
        }
        action.or(whitespace.then_some(AttributeAction::Localize))
    }

    // Tags

    fn start_tag(&mut self, tag: StartTag<'_, 'a>) {
        let name = tag.tag.name;
        let element = self.element(name);
        let kinds = self.kinds(element, |attribute| tag.value(attribute));
        let rule = Rule::for_start_tag(name, kinds);
        let inline = rule.is_inline() && !self.state.excluded();
        self.prepare(inline);
        let ends_unit = matches!(rule.kind, Some(RuleKind::TextUnit | RuleKind::Group));
        if !self.config.well_formed && self.builder.in_unit() && !inline && ends_unit {
            self.builder.end_unit();
        }
        self.name = None;
        let self_closing = tag.tag.is_self_closing(self.input);
        if !self_closing && !self.element_list[element].void {
            self.open(&tag, rule, kinds);
        }
        self.translate_start_tag(&tag, element, rule, self_closing);
        self.builder
            .set_preserve_whitespace(self.state.preserves_whitespace());
        self.declare_encoding(&tag);
    }

    /// Updates the state for an element that has content.
    fn open(&mut self, tag: &StartTag<'_, 'a>, rule: Rule<'a>, kinds: Kinds) {
        let name = tag.tag.name;
        let forced = tag
            .value("translate")
            .is_some_and(|value| value.eq_ignore_ascii_case("yes"));
        self.state.open(rule, forced);
        if kinds.contains(Kinds::PRESERVE_WHITESPACE) {
            self.state.preserve_whitespace(name, rule.applies);
            return;
        }
        if !self.whitespace_rules {
            return;
        }
        let holds =
            |condition: &Condition| condition.holds(tag.value(&condition.attribute).as_deref());
        for attribute in tag.attributes {
            if attribute.value.as_ref().is_none_or(Range::is_empty) {
                continue;
            }
            // Unlike elsewhere, the case of the name matters.
            let rules = || {
                let rules = self.config.attributes.matching(tag.name(attribute));
                rules.filter(|rule| rule.condition.as_ref().is_none_or(holds))
            };
            let preserve = rules().find_map(|rule| rule.preserve.as_ref());
            let preserve = preserve.is_some_and(holds);
            let collapse = rules().find_map(|rule| rule.collapse.as_ref());
            if preserve || collapse.is_some_and(holds) {
                self.state.preserve_whitespace(name, preserve);
            }
        }
    }

    fn translate_start_tag(
        &mut self,
        tag: &StartTag<'_, 'a>,
        element: usize,
        rule: Rule<'a>,
        self_closing: bool,
    ) {
        let name = tag.tag.name;
        let span = tag.tag.span();
        if self.config.dialect == Dialect::Html && tag.tag.is_named("html") {
            self.direction(tag);
        }
        if self.state.excluded() || rule.kind == Some(RuleKind::Excluded) {
            return self.builder.add_to_part();
        }
        if self.state.inline_excluded() || rule.kind == Some(RuleKind::InlineExcluded) {
            if !self.builder.in_unit() {
                self.start_unit(false, span.start);
            }
            self.builder.protect(span, tag.show(self.config.tidy).text);
            if self_closing {
                self.builder.end_protected();
            }
            return;
        }
        self.builder.end_protected();

        let shown = tag.show(self.config.tidy);
        let inline = matches!(
            rule.effective(),
            Some(RuleKind::Inline | RuleKind::InlineIncluded)
        );
        let subfilter = self.subfilters.text;
        let subfilter = subfilter.filter(|_| !inline && !tag.attributes.is_empty());
        let special = self.special_attributes(tag, element, &shown, subfilter.is_some());
        let identifier = special
            .iter()
            .rfind(|s| s.action == AttributeAction::Identify);
        let tidy = self.config.dialect == Dialect::Html
            && rule.effective() == Some(RuleKind::Group)
            && !self.state.preserves_whitespace();
        let identifier: Option<Cow<'a, str>> = identifier.map(|special| {
            let attribute = &tag.attributes[special.index];
            let value = attribute.value.clone().unwrap_or_default();
            let mut value = decode(&self.input[value]);
            if tidy {
                // Okapi does this to the names of groups only.
                let words = value.split(is_whitespace).filter(|word| !word.is_empty());
                value = words.collect::<Vec<_>>().join(" ").into();
            }
            format!("{value}-{}", tag.name(attribute)).into()
        });
        self.name.clone_from(&identifier);
        if let Some(filter) = subfilter {
            self.embed_attributes(filter, tag, &special);
            if rule.effective() == Some(RuleKind::TextUnit) {
                let element_type = self.element_type(element, name);
                self.builder.set_unit_type(element_type);
            }
            return;
        }
        match rule.effective() {
            Some(RuleKind::Inline | RuleKind::InlineIncluded) => {
                if !self.builder.in_unit() {
                    self.start_unit(false, span.start);
                }
                self.name = identifier;
                let kind = match !self_closing
                    && (self.config.well_formed
                        || elements::requires_end_tag(&self.element_list[element].name))
                {
                    true => CodeKind::Open,
                    false => CodeKind::Placeholder,
                };
                let data = match special.is_empty() {
                    true => shown.text,
                    false => self.refer(tag, shown, &special).into(),
                };
                let code_type = self.element_type(element, name);
                self.builder.code(kind, code_type, data, span);
            }
            Some(RuleKind::TextUnit) => {
                if special.is_empty() && self_closing {
                    self.builder.add_to_part();
                } else {
                    self.start_unit(true, span.end);
                    self.special(tag, &special, |_, _| {});
                }
                let element_type = self.element_type(element, name);
                self.builder.set_unit_type(element_type);
            }
            Some(RuleKind::Group) if !special.is_empty() || !self_closing => {
                let id = self.builder.next_group();
                self.special(tag, &special, |_, _| {});
                let element_type = self.element_type(element, name);
                self.builder.start_group(identifier, element_type, id, span);
            }
            _ if special.is_empty() => self.builder.add_to_part(),
            _ => {
                self.builder.start_part(identifier.is_some());
                self.special(tag, &special, |_, _| {});
                self.builder.end_part();
            }
        }
    }

    /// The attributes that need more than copying, in the order shown. `empty` says that
    /// those to translate count even without a value.
    fn special_attributes(
        &mut self,
        tag: &StartTag<'_, 'a>,
        element: usize,
        shown: &Shown<'_, 'a>,
        empty: bool,
    ) -> Vec<Special> {
        let mut special = Vec::new();
        for (index, place) in shown.attributes() {
            let attribute = &tag.attributes[index];
            let Some(value) = &attribute.value else {
                continue;
            };
            if value.is_empty() && !empty {
                continue;
            }
            let name = tag.name(attribute);
            if let Some(action) = self.action(element, name, |name| tag.value(name))
                && (!value.is_empty() || action == AttributeAction::Translate)
            {
                special.push(Special {
                    index,
                    action,
                    shown: place,
                });
            }
        }
        special
    }

    /// Sends the units and properties in attributes. `each` gets the units.
    fn special(
        &mut self,
        tag: &StartTag<'_, 'a>,
        special: &[Special],
        mut each: impl FnMut(&Special, ResourceId),
    ) {
        for item in special {
            let attribute = &tag.attributes[item.index];
            let Some(value) = attribute.value.clone() else {
                continue;
            };
            let name = tag.name(attribute);
            let language = match self.config.dialect {
                Dialect::Html => is_language(tag, name),
                Dialect::Xml => name.eq_ignore_ascii_case("xml:lang"),
            };
            match item.action {
                AttributeAction::Translate => {
                    let id = self.builder.attribute_unit(AttributeUnit {
                        unit_type: match language {
                            true => "language".into(),
                            false => name.into(),
                        },
                        value,
                        quoted: attribute.quoted,
                        preserve_whitespace: self.state.preserves_whitespace(),
                    });
                    each(item, id);
                }
                AttributeAction::Localize if language => {
                    self.builder.property(PropertyKind::Language, value);
                }
                _ => {}
            }
        }
    }

    /// Sends the units in the attributes of an inline tag and returns the content of
    /// its code, which refers to them.
    fn refer(
        &mut self,
        tag: &StartTag<'_, 'a>,
        shown: Shown<'_, 'a>,
        special: &[Special],
    ) -> String {
        let only_text = special
            .iter()
            .all(|special| special.action == AttributeAction::Translate);
        // Okapi keeps other attributes in a document part of their own.
        let part = (!only_text).then(|| self.builder.next_part());
        let mut data = String::with_capacity(shown.text.len());
        let mut copied = 0;
        let mut marked = Vec::new();
        self.special(tag, special, |special, unit| {
            let place = match only_text {
                true => &special.shown.whole,
                false => &special.shown.value,
            };
            data.push_str(&shown.text[copied..place.start]);
            let marker = format!("[#${unit}]");
            data.push_str(&marker);
            // A subfilter would translate the marker as the value.
            marked.push((special.shown.whole.clone(), marker));
            copied = place.end;
        });
        data.push_str(&shown.text[copied..]);
        if self.subfilters.text.is_some() {
            // Without tidying, the tag is shown as it is written.
            let start = tag.tag.start;
            for (place, marker) in marked {
                let place = start + place.start..start + place.end;
                self.builder.mark(place, marker);
            }
        }
        if part.is_some() {
            let is_named = |special: &Special| special.action == AttributeAction::Identify;
            self.builder.send_part(special.iter().any(is_named));
        }
        // Whatever is not text afterwards ends the unit, as in Okapi.
        self.builder.drop_part();
        match part {
            Some(part) if !self.config.reference_display_text => format!("[#${part}]"),
            _ => data,
        }
    }

    /// Extracts the documents in the attributes of a tag. The tag starts no unit or group
    /// then, but it takes some numbers of document parts.
    fn embed_attributes(
        &mut self,
        filter: &dyn Filter,
        tag: &StartTag<'_, 'a>,
        special: &[Special],
    ) {
        let input = self.input;
        self.builder.add_to_part();
        self.builder.end_part();
        let mut special = special.iter().peekable();
        for (index, attribute) in tag.attributes.iter().enumerate() {
            self.builder.add_to_part();
            let action = special.next_if(|special| special.index == index);
            let Some(value) = attribute.value.clone() else {
                continue;
            };
            match action.map(|special| special.action) {
                Some(AttributeAction::Translate) => {
                    self.builder.end_part();
                    let parent = self.builder.parent();
                    let content = decode(&input[value.clone()]);
                    let place = match attribute.quoted {
                        true => Place::Quoted,
                        false => Place::Unquoted,
                    };
                    self.embed(filter, parent, Site::new(place, value), content);
                    self.builder.add_to_part();
                }
                Some(AttributeAction::Localize)
                    if tag.name(attribute).eq_ignore_ascii_case("xml:lang") =>
                {
                    self.builder.property(PropertyKind::Language, value);
                }
                _ => {}
            }
        }
        self.builder.add_to_part();
        self.builder.end_part();
    }

    fn embed(
        &mut self,
        filter: &dyn Filter,
        parent: (SectionParent, Option<Cow<'a, str>>),
        site: Site,
        content: Cow<'a, str>,
    ) {
        if let Err(error) = self.builder.subdocument(filter, parent, site, content) {
            self.error.get_or_insert(error);
        }
    }

    /// Reports where the text direction of the document is, or could be.
    fn direction(&mut self, tag: &StartTag<'_, 'a>) {
        let mut attributes = tag.attributes.iter();
        let direction = attributes.find(|a| tag.name(a).eq_ignore_ascii_case("dir"));
        let span = match direction {
            Some(attribute) => {
                let before = &self.input[..attribute.name.start];
                before.trim_end_matches(is_whitespace).len()..attribute.end()
            }
            None => {
                let after_name = tag.tag.start + 1 + tag.tag.name.len();
                after_name..after_name
            }
        };
        self.builder.property(PropertyKind::Direction, span);
    }

    /// Does what Okapi does when it inserts a `<meta>` naming the encoding after
    /// `<head>`. The tag itself is not text.
    fn declare_encoding(&mut self, tag: &StartTag<'_, 'a>) {
        if !self.lacks_encoding {
            return;
        }
        if tag.tag.is_named("html") {
            for attribute in tag.attributes {
                let name = tag.name(attribute);
                if (name == "xmlns" || name.starts_with("xmlns:"))
                    && tag
                        .value(name)
                        .is_some_and(|value| value != XHTML_NAMESPACE)
                {
                    self.lacks_encoding = false;
                }
            }
        } else if tag.tag.is_named("head") {
            self.lacks_encoding = false;
            let value = |name: &str| match name {
                "http-equiv" => Some(Cow::Borrowed("Content-Type")),
                "content" => Some(Cow::Borrowed("text/html; charset=UTF-8")),
                _ => None,
            };
            let element = self.element("meta");
            self.name = None;
            self.prepare(false);
            let special = self.action(element, "content", value).is_some()
                || self.action(element, "http-equiv", value).is_some();
            let rule = Rule::for_start_tag("meta", self.kinds(element, value));
            let excluded = self.state.excluded() || rule.kind == Some(RuleKind::Excluded);
            if special && !excluded {
                self.builder.start_part(false);
                self.builder.end_part();
            } else {
                self.builder.add_to_part();
            }
        }
    }

    fn end_tag(&mut self, tag: Tag<'a>) {
        let name = tag.name;
        let element = self.element(name);
        let kinds = self.element_list[element].kinds;
        let rule = self.state.rule_for_end_tag(name, kinds);
        let inline = rule.is_some_and(|rule| rule.is_inline()) && !self.state.excluded();
        self.prepare(inline);
        let preserving = kinds.contains(Kinds::PRESERVE_WHITESPACE);
        let shown = &self.input[tag.span()];
        if self.state.excluded() {
            self.builder.add_to_part();
            self.state.close(name, rule, preserving);
            return;
        }
        if self.state.inline_excluded() {
            self.state.close(name, rule, preserving);
            self.builder.protect(tag.span(), shown.into());
            return;
        }
        match rule.and_then(|rule| rule.effective()) {
            Some(RuleKind::Inline | RuleKind::InlineIncluded) => {
                if !self.builder.in_unit() {
                    self.start_unit(false, tag.start);
                }
                let code_type = self.element_type(element, name);
                self.builder
                    .code(CodeKind::Close, code_type, shown.into(), tag.span());
            }
            Some(RuleKind::Group) => {
                if self.builder.in_unit() {
                    self.builder.end_unit();
                }
                match self.builder.in_group() {
                    true => self.builder.end_group(),
                    false => self.builder.add_to_part(),
                }
            }
            Some(RuleKind::TextUnit) => {
                if !self.builder.in_unit() {
                    self.builder.start_part(false);
                    self.builder.end_part();
                } else if let Some(filter) = self.subfilters.text {
                    if let Some(text) = self.builder.take_unit() {
                        let content = embed::content(self.config, self.input, &text.site);
                        self.embed(filter, (text.parent, text.name), text.site, content);
                    }
                    self.builder.add_to_part();
                } else if self.builder.has_content(self.state.preserves_whitespace()) {
                    self.builder.end_unit();
                } else {
                    self.builder.discard_unit();
                    self.builder.add_to_part();
                }
            }
            _ => self.builder.add_to_part(),
        }
        self.state.close(name, rule, preserving);
    }

    /// A comment, a declaration, a CDATA section or a server tag.
    fn special_tag(&mut self, tag: Tag<'a>) {
        let element = self.element(tag.name);
        let rule = Rule::for_start_tag(tag.name, self.kinds(element, |_| None));
        let in_text = matches!(tag.kind, TagKind::Comment | TagKind::ProcessingInstruction)
            && self.builder.in_unit();
        let inline = rule.applies
            && (rule.is_inline()
                || in_text
                || (self.config.inline_cdata && tag.kind == TagKind::Cdata));
        self.prepare(inline && !self.state.excluded());
        let shown = &self.input[tag.span()];
        let code_type = match tag.kind {
            TagKind::Cdata => return self.cdata(tag),
            TagKind::Comment => "comment",
            _ => "processing-instruction",
        };
        if tag.is_markup_declaration() {
            // Okapi loses these.
        } else if !in_text || self.state.excluded() {
            self.builder.add_to_part();
        } else if self.state.inline_excluded() {
            self.builder.protect(tag.span(), shown.into());
        } else {
            let kind = CodeKind::Placeholder;
            self.builder
                .code(kind, code_type.into(), shown.into(), tag.span());
        }
    }

    fn cdata(&mut self, tag: Tag<'a>) {
        let content = tag.start + tag.name.len() + 1..tag.end - "]]>".len();
        if !self.config.inline_cdata {
            self.builder.end_part();
        }
        if self.state.excluded() {
            self.builder.add_to_part();
        } else if let Some(filter) = self.subfilters.cdata {
            let parent = self.builder.parent();
            let text = Cow::Borrowed(&self.input[content.clone()]);
            let site = Site::new(Place::Verbatim, content);
            self.embed(filter, parent, site, text);
            self.builder.add_to_part();
        } else if self.config.inline_cdata {
            if !self.builder.in_unit() {
                self.start_unit(false, tag.start);
            }
            // Okapi takes the section out of an element that is not to be translated.
            let start = self.builder.split_protected(tag.span());
            let end = content.end..tag.end;
            let shown = |span: Range<usize>| Cow::Borrowed(&self.input[span]);
            let (open, close) = (shown(tag.start..content.start), shown(end.clone()));
            let builder = &mut self.builder;
            builder.code(CodeKind::Open, "cdata".into(), open, start..content.start);
            builder.text(content);
            builder.code(CodeKind::Close, "cdata".into(), close, end);
        } else {
            self.start_unit(true, content.start);
            self.builder.text(content);
            self.builder.set_unit_type("cdata".into());
            self.builder.set_place(Place::Verbatim);
            self.builder.end_unit();
        }
    }
}

/// Whether an attribute holds the language of the document or a part of it.
fn is_language(tag: &StartTag<'_, '_>, name: &str) -> bool {
    let is = |other: &str| name.eq_ignore_ascii_case(other);
    is("lang")
        || is("xml:lang")
        || (is("content")
            && tag.tag.is_named("meta")
            && tag
                .value("http-equiv")
                .is_some_and(|value| value.eq_ignore_ascii_case("content-language")))
}
