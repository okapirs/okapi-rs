//! Okapi's YAML configuration of tag filters.

use std::collections::HashMap;

use okapi_core::{CodeFinder, FilterError, Params, Pattern};
use yaml_rust2::Yaml;

use crate::rules::{Kinds, RuleKind};
use crate::yaml;

/// How quotes in translated text are written. The quote around an attribute is
/// always escaped inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteMode {
    Unescaped,
    /// `&quot;` and `&apos;`.
    All,
    /// `&quot;` and `&#39;`.
    NumericSingle,
    /// `&quot;` only.
    DoubleOnly,
}

/// The two filters that share this configuration format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Html,
    Xml,
}

/// The options and extraction rules of Okapi's `okf_html`.
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) dialect: Dialect,
    /// Trust that every tag is closed. Otherwise a new paragraph ends the last one.
    pub(crate) well_formed: bool,
    pub(crate) preserve_whitespace: bool,
    pub(crate) exclude_by_default: bool,
    /// Show tags that have unquoted attributes with quotes.
    pub(crate) tidy: bool,
    /// Whether Okapi would add a `<meta>` naming the encoding. That tag does not
    /// appear here, but it takes a number.
    pub(crate) declare_encoding: bool,
    pub(crate) inline_cdata: bool,
    pub(crate) preserve_references: bool,
    pub(crate) reference_display_text: bool,
    pub(crate) escape_characters: String,
    pub(crate) quote_mode: QuoteMode,
    pub(crate) keep_ampersands: bool,
    /// Write `>` as `&gt;` everywhere.
    pub(crate) escape_greater: bool,
    pub(crate) escape_no_break_space: bool,
    pub(crate) escape_line_breaks: bool,
    pub(crate) code_finder: Option<CodeFinder>,
    pub(crate) elements: RuleSet<ElementRule>,
    pub(crate) attributes: RuleSet<AttributeRule>,
}

/// Rules by lower-case name. Some names are patterns.
#[derive(Debug, Clone)]
pub struct RuleSet<T> {
    exact: HashMap<String, T>,
    patterns: Vec<(Pattern, T)>,
}

impl<T> RuleSet<T> {
    /// All rules for a name, the one naming it first.
    pub fn matching(&self, name: &str) -> impl Iterator<Item = &T> {
        let patterns = self.patterns.iter();
        let matching = patterns.filter(move |(pattern, _)| pattern.is_match(name));
        let exact = self.exact.get(name);
        exact.into_iter().chain(matching.map(|(_, rule)| rule))
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let patterns = self.patterns.iter().map(|(_, rule)| rule);
        self.exact.values().chain(patterns)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ElementRule {
    pub kinds: Kinds,
    pub condition: Option<Condition>,
    /// The type of the element's units and codes, if not its name.
    pub element_type: Option<String>,
    pub attributes: Vec<ElementAttribute>,
}

/// What an element rule says about one of the element's attributes.
#[derive(Debug, Clone)]
pub struct ElementAttribute {
    pub name: String,
    pub action: AttributeAction,
    /// If there are any, one of them has to hold.
    pub conditions: Vec<Condition>,
}

/// In order of priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AttributeAction {
    Translate,
    /// Not text, but may depend on the language.
    Localize,
    ReadOnly,
    /// Names the units of the element.
    Identify,
}

#[derive(Debug, Clone, Default)]
pub struct AttributeRule {
    pub actions: Vec<AttributeAction>,
    pub condition: Option<Condition>,
    pub scope: Scope,
    /// Set when the rule is about whitespace.
    pub preserve: Option<Condition>,
    pub collapse: Option<Condition>,
}

#[derive(Debug, Clone, Default)]
pub enum Scope {
    #[default]
    All,
    AllExcept(Vec<String>),
    Only(Vec<String>),
}

impl Scope {
    pub fn includes(&self, element: &str) -> bool {
        match self {
            Self::All => true,
            Self::AllExcept(names) => !names.iter().any(|name| name == element),
            Self::Only(names) => names.iter().any(|name| name == element),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Condition {
    pub attribute: String,
    pub test: Test,
}

#[derive(Debug, Clone)]
pub enum Test {
    /// Equal to one of these, ignoring case.
    OneOf(Vec<String>),
    /// Different from all of these. A missing attribute is.
    NoneOf(Vec<String>),
    /// Matches one of these as a whole.
    Matches(Vec<Pattern>),
}

impl Condition {
    pub fn holds(&self, value: Option<&str>) -> bool {
        let equals = |expected: &String| value.is_some_and(|value| same(value, expected));
        match &self.test {
            Test::OneOf(expected) => expected.iter().any(equals),
            Test::NoneOf(expected) => !expected.iter().any(equals),
            Test::Matches(patterns) => {
                value.is_some_and(|value| patterns.iter().any(|pattern| pattern.is_match(value)))
            }
        }
    }
}

/// Whether two texts are equal apart from case.
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() && a.to_lowercase() == b.to_lowercase())
}

impl Config {
    /// Okapi's default, for HTML as it is found.
    pub fn html() -> Self {
        Self::from_yaml(include_str!("../config/nonwellformedConfiguration.yml"))
            .expect("the built-in configuration is valid")
    }

    /// For XHTML and other HTML in which every tag is closed.
    pub fn xhtml() -> Self {
        Self::from_yaml(include_str!("../config/wellformedConfiguration.yml"))
            .expect("the built-in configuration is valid")
    }

    /// Reads an `okf_html@….fprm` file.
    pub fn from_yaml(text: &str) -> Result<Self, FilterError> {
        let root = yaml::load(text).map_err(|error| invalid(&error))?;
        for key in [CDATA_SUBFILTER, TEXT_SUBFILTER] {
            if subfilter(&root, key).is_some() {
                let message = format!("{key} in the HTML filter");
                return Err(FilterError::Unsupported(message));
            }
        }
        Self::from_root(&root, Dialect::Html)
    }

    fn from_root(root: &Yaml, dialect: Dialect) -> Result<Self, FilterError> {
        let is_html = dialect == Dialect::Html;
        let flag = |name: &str, default: bool| match &root[name] {
            Yaml::BadValue | Yaml::Null => Ok(default),
            value => value
                .as_bool()
                .ok_or_else(|| invalid(&format!("{name} has to be true or false"))),
        };
        let quote_mode = match (flag("quoteModeDefined", false)?, root["quoteMode"].as_i64()) {
            (true, Some(0)) => QuoteMode::Unescaped,
            (true, Some(1)) => QuoteMode::All,
            (true, Some(2)) => QuoteMode::NumericSingle,
            (true, Some(3)) => QuoteMode::DoubleOnly,
            _ if is_html => QuoteMode::NumericSingle,
            _ => QuoteMode::All,
        };
        let code_finder = match flag("useCodeFinder", false)? {
            true => {
                let rules = Params::parse(root["codeFinderRules"].as_str().unwrap_or_default());
                Some(CodeFinder::new(&CodeFinder::rules_from_params(&rules, ""))?)
            }
            false => None,
        };
        Ok(Self {
            dialect,
            well_formed: !is_html || flag("assumeWellformed", false)?,
            preserve_whitespace: flag("preserve_whitespace", true)?,
            exclude_by_default: flag("exclude_by_default", false)?,
            tidy: is_html && flag("cleanupHtml", true)?,
            declare_encoding: is_html && !flag("skipEncodingDeclaration", false)?,
            inline_cdata: flag("inlineCdata", false)?,
            preserve_references: flag("preserve_character_entities", false)?,
            reference_display_text: flag("referenceCodeDisplayText", false)?,
            escape_characters: root["escapeCharacters"]
                .as_str()
                .filter(|_| is_html)
                .unwrap_or_default()
                .to_owned(),
            quote_mode,
            keep_ampersands: is_html && flag("unescapedAmpersand", false)?,
            escape_greater: !is_html && flag("escapeGT", false)?,
            escape_no_break_space: !is_html && flag("escapeNbsp", false)?,
            escape_line_breaks: !is_html && flag("escapeLineBreak", false)?,
            code_finder: code_finder.filter(|finder| !finder.is_empty()),
            elements: rule_set(&root["elements"], element_rule)?,
            attributes: rule_set(&root["attributes"], attribute_rule)?,
        })
    }
}

const CDATA_SUBFILTER: &str = "global_cdata_subfilter";
const TEXT_SUBFILTER: &str = "global_pcdata_subfilter";

fn subfilter(root: &Yaml, key: &str) -> Option<String> {
    let name = root[key].as_str()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// The options and extraction rules of Okapi's `okf_xmlstream`.
#[derive(Debug, Clone)]
pub struct XmlConfig {
    pub(crate) rules: Config,
    /// The name of the filter for CDATA sections, if they are documents of their own.
    pub cdata_subfilter: Option<String>,
    /// The name of the filter for the text of elements with the rule `TEXTUNIT` and for
    /// translatable attributes, if those are documents of their own.
    pub text_subfilter: Option<String>,
}

impl Default for XmlConfig {
    /// Okapi's default: all text is translatable and no element is inline.
    fn default() -> Self {
        Self::built_in(include_str!("../config/xml/default.yml"))
    }
}

impl XmlConfig {
    /// For DITA topics and maps.
    pub fn dita() -> Self {
        Self::built_in(include_str!("../config/xml/dita.yml"))
    }

    /// For properties files of Java in XML, with HTML in CDATA sections.
    pub fn java_properties() -> Self {
        Self::built_in(include_str!("../config/xml/javaPropertiesXml.yml"))
    }

    fn built_in(text: &str) -> Self {
        Self::from_yaml(text).expect("the built-in configuration is valid")
    }

    /// Reads an `okf_xmlstream@….fprm` file.
    pub fn from_yaml(text: &str) -> Result<Self, FilterError> {
        let root = yaml::load(text).map_err(|error| invalid(&error))?;
        Ok(Self {
            rules: Config::from_root(&root, Dialect::Xml)?,
            cdata_subfilter: subfilter(&root, CDATA_SUBFILTER),
            text_subfilter: subfilter(&root, TEXT_SUBFILTER),
        })
    }
}

fn invalid(problem: &dyn std::fmt::Display) -> FilterError {
    FilterError::Unsupported(format!("this configuration: {problem}"))
}

fn rule_set<T: Clone>(
    yaml: &Yaml,
    read: fn(&Yaml) -> Result<T, FilterError>,
) -> Result<RuleSet<T>, FilterError> {
    let mut rules = RuleSet {
        exact: HashMap::new(),
        patterns: Vec::new(),
    };
    for (name, rule) in yaml.as_hash().into_iter().flatten() {
        let name = scalar(name)?;
        let rule = read(rule).map_err(|error| match error {
            FilterError::Unsupported(what) => FilterError::Unsupported(format!("{what} ({name})")),
            other => other,
        })?;
        if name.contains(|c| "({^$|})?*+[]".contains(c)) {
            rules.patterns.push((Pattern::whole(&name)?, rule.clone()));
        }
        rules.exact.insert(name, rule);
    }
    Ok(rules)
}

fn element_rule(yaml: &Yaml) -> Result<ElementRule, FilterError> {
    let mut rule = ElementRule {
        condition: optional_condition(&yaml["conditions"])?,
        element_type: yaml["elementType"].as_str().map(str::to_owned),
        ..ElementRule::default()
    };
    for kind in list(&yaml["ruleTypes"])? {
        rule.kinds |= match kind.to_ascii_uppercase().as_str() {
            "INLINE" => RuleKind::Inline.into(),
            "INLINE_EXCLUDED" => RuleKind::InlineExcluded.into(),
            "INLINE_INCLUDED" => RuleKind::InlineIncluded.into(),
            "EXCLUDE" => RuleKind::Excluded.into(),
            "INCLUDE" => RuleKind::Included.into(),
            "GROUP" => RuleKind::Group.into(),
            "TEXTUNIT" => RuleKind::TextUnit.into(),
            "PRESERVE_WHITESPACE" => Kinds::PRESERVE_WHITESPACE,
            "ATTRIBUTES_ONLY" | "SCRIPT" | "SERVER" => Kinds::default(),
            _ => return Err(invalid(&format!("unknown rule type {kind}"))),
        };
    }
    for (key, action) in [
        ("translatableAttributes", AttributeAction::Translate),
        ("writableLocalizableAttributes", AttributeAction::Localize),
        ("readOnlyLocalizableAttributes", AttributeAction::ReadOnly),
        ("idAttributes", AttributeAction::Identify),
    ] {
        let mut add = |name: String, conditions| {
            rule.attributes.push(ElementAttribute {
                name,
                action,
                conditions,
            });
        };
        match &yaml[key] {
            Yaml::Hash(attributes) => {
                for (name, conditions) in attributes {
                    let conditions = match conditions {
                        Yaml::Null => Vec::new(),
                        Yaml::Array(all) if matches!(all.first(), Some(Yaml::Array(_))) => {
                            all.iter().map(condition).collect::<Result<_, _>>()?
                        }
                        single => vec![condition(single)?],
                    };
                    add(scalar(name)?, conditions);
                }
            }
            names => list(names)?
                .into_iter()
                .for_each(|name| add(name.to_lowercase(), Vec::new())),
        }
    }
    Ok(rule)
}

fn attribute_rule(yaml: &Yaml) -> Result<AttributeRule, FilterError> {
    let mut rule = AttributeRule {
        condition: optional_condition(&yaml["conditions"])?,
        preserve: optional_condition(&yaml["preserve"])?,
        collapse: optional_condition(&yaml["default"])?,
        ..AttributeRule::default()
    };
    for kind in list(&yaml["ruleTypes"])? {
        rule.actions.push(match kind.to_ascii_uppercase().as_str() {
            "ATTRIBUTE_TRANS" => AttributeAction::Translate,
            "ATTRIBUTE_WRITABLE" => AttributeAction::Localize,
            "ATTRIBUTE_READONLY" => AttributeAction::ReadOnly,
            "ATTRIBUTE_ID" => AttributeAction::Identify,
            "ATTRIBUTE_PRESERVE_WHITESPACE" | "ATTRIBUTES_ONLY" => continue,
            _ => return Err(invalid(&format!("unknown rule type {kind}"))),
        });
    }
    let names = |key: &str| -> Result<Vec<String>, FilterError> {
        let names = list(&yaml[key])?;
        Ok(names.iter().map(|name| name.to_lowercase()).collect())
    };
    if !yaml["allElementsExcept"].is_badvalue() {
        rule.scope = Scope::AllExcept(names("allElementsExcept")?);
    } else if !yaml["onlyTheseElements"].is_badvalue() {
        rule.scope = Scope::Only(names("onlyTheseElements")?);
    }
    Ok(rule)
}

fn optional_condition(yaml: &Yaml) -> Result<Option<Condition>, FilterError> {
    match yaml {
        Yaml::BadValue | Yaml::Null => Ok(None),
        yaml => condition(yaml).map(Some),
    }
}

/// Reads `[attribute, comparison, value or list of values]`.
fn condition(yaml: &Yaml) -> Result<Condition, FilterError> {
    let Some([attribute, comparison, values]) = yaml.as_vec().map(Vec::as_slice) else {
        return Err(invalid(
            &"a condition needs an attribute, a comparison and a value",
        ));
    };
    let text = |value: &Yaml| match value.as_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(invalid(&"values in conditions have to be quoted")),
    };
    let values: Vec<String> = match values {
        Yaml::Array(values) => values.iter().map(text).collect::<Result<_, _>>()?,
        value => vec![text(value)?],
    };
    let comparison = scalar(comparison)?;
    Ok(Condition {
        attribute: scalar(attribute)?.to_lowercase(),
        test: match comparison.to_ascii_uppercase().as_str() {
            "EQUALS" => Test::OneOf(values),
            "NOT_EQUALS" => Test::NoneOf(values),
            "MATCHES" => Test::Matches(
                values
                    .iter()
                    .map(|value| Pattern::whole(value))
                    .collect::<Result<_, _>>()?,
            ),
            _ => return Err(invalid(&format!("unknown comparison {comparison}"))),
        },
    })
}

fn list(yaml: &Yaml) -> Result<Vec<String>, FilterError> {
    match yaml {
        Yaml::BadValue | Yaml::Null => Ok(Vec::new()),
        Yaml::Array(items) => items.iter().map(scalar).collect(),
        single => Ok(vec![scalar(single)?]),
    }
}

fn scalar(yaml: &Yaml) -> Result<String, FilterError> {
    match yaml {
        Yaml::String(text) | Yaml::Real(text) => Ok(text.clone()),
        Yaml::Integer(number) => Ok(number.to_string()),
        Yaml::Boolean(value) => Ok(value.to_string()),
        _ => Err(invalid(&"a name was expected")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_configurations_load() {
        assert!(!Config::html().well_formed);
        assert!(Config::xhtml().well_formed);
        assert!(!Config::html().preserve_whitespace);
        assert_eq!(XmlConfig::default().cdata_subfilter, None);
        assert_eq!(XmlConfig::dita().rules.elements.matching("b").count(), 3);
        let properties = XmlConfig::java_properties();
        assert_eq!(properties.cdata_subfilter.as_deref(), Some("okf_html"));
    }

    #[test]
    fn rules_by_name_and_by_pattern() {
        let config = Config::from_yaml(
            "elements:\n  b: {ruleTypes: [INLINE], elementType: bold}\n  'h[1-6]': {ruleTypes: [TEXTUNIT]}\n  '.*': {ruleTypes: [EXCLUDE], conditions: [translate, EQUALS, 'no']}",
        )
        .unwrap();
        assert_eq!(config.elements.matching("b").count(), 2);
        assert_eq!(config.elements.matching("h1").count(), 2);
        assert_eq!(config.elements.matching("h7").count(), 1);
    }

    #[test]
    fn conditions() {
        let holds = |yaml: &str, value| {
            condition(&crate::yaml::load(yaml).unwrap())
                .unwrap()
                .holds(value)
        };
        assert!(holds("[a, EQUALS, [x, 'YES']]", Some("yes")));
        assert!(!holds("[a, EQUALS, x]", None));
        assert!(holds("[a, NOT_EQUALS, [x, y]]", None));
        assert!(!holds("[a, NOT_EQUALS, [x, y]]", Some("Y")));
        assert!(holds("[a, MATCHES, 'x+']", Some("xx")));
        assert!(!holds("[a, MATCHES, 'x+']", Some("xxy")));
    }

    #[test]
    fn mistakes_are_reported() {
        for (yaml, expected) in [
            (
                "elements: {p: {ruleTypes: [TEXT]}}",
                "unknown rule type TEXT (p)",
            ),
            (
                "elements: {p: {conditions: [a, IS, 'b']}}",
                "unknown comparison IS",
            ),
            ("elements: {p: {conditions: [a, EQUALS, true]}}", "quoted"),
            ("global_cdata_subfilter: okf_json", "global_cdata_subfilter"),
            ("a: [", "configuration"),
        ] {
            let error = Config::from_yaml(yaml).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
