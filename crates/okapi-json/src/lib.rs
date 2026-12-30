//! Okapi's JSON filter (`okf_json`).
//!
//! Text units, their names, groups and metadata match the original. It differs
//! where the original loses data:
//!
//! - whitespace and comments around keys and commas are never moved or repeated;
//! - `\'` in a single-quoted string is an apostrophe, not a backslash and one;
//! - an escaped quote written as `\u0022` does not end the string;
//! - control characters and unpaired surrogates become inline codes instead of
//!   making the XLIFF invalid.
//!
//! Two more differences affect names, with `use_id_stack` and without
//! `leading_slash` respectively:
//!
//! - an object with several identifiers does not leave one behind for later objects;
//! - an empty path is an empty name instead of a crash.
//!
//! Like Okapi, it gives a note, metadata or an identifier in an object without text to
//! the next object that has some, and takes them from the outer object once an inner
//! one has used them.
//!
//! Another filter can read the values, see [`JsonFilter::with_subfilter`]. In those,
//! an unpaired surrogate becomes U+FFFD in the text and in what a merge changes.

mod chars;
mod config;
mod extract;
mod parser;
mod text;

pub use config::Config;

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use okapi_core::{
    Embedding, Escaper, Event, FOUND_CODE_TYPE, Filter, FilterError, Output, Part, Place,
    Replacement, ReplacementPart, Site, TextFragment, TextUnit,
};

use config::Rules;
use extract::Extractor;

#[derive(Clone)]
pub struct JsonFilter {
    config: Config,
    rules: Rules,
    subfilter: Option<Arc<dyn Filter + Send + Sync>>,
}

impl JsonFilter {
    /// Fails if the configuration needs a subfilter, see [`Config::uses_subfilter`] and
    /// [`JsonFilter::with_subfilter`].
    pub fn new(config: Config) -> Result<Self, FilterError> {
        if config.uses_subfilter() {
            let message = format!("the subfilter {} was not given", config.subfilter);
            return Err(FilterError::Unsupported(message));
        }
        Self::build(config, None)
    }

    /// A filter whose values, or those that `subfilter_rules` matches, are documents
    /// that `subfilter` reads. The caller has to find the one that the configuration
    /// names, as this crate does not know other filters. The name itself is not looked
    /// at here, but with a code finder the subfilter is not used.
    pub fn with_subfilter(
        config: Config,
        subfilter: Arc<dyn Filter + Send + Sync>,
    ) -> Result<Self, FilterError> {
        // Okapi has no subfilter together with a code finder.
        let subfilter = config.code_finder_rules.is_none().then_some(subfilter);
        Self::build(config, subfilter)
    }

    fn build(
        config: Config,
        subfilter: Option<Arc<dyn Filter + Send + Sync>>,
    ) -> Result<Self, FilterError> {
        let rules = Rules::compile(&config)?;
        Ok(Self {
            config,
            rules,
            subfilter,
        })
    }
}

impl fmt::Debug for JsonFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonFilter")
            .field("config", &self.config)
            .field(
                "subfilter",
                &self.subfilter.as_ref().map(|filter| filter.id()),
            )
            .finish_non_exhaustive()
    }
}

impl Embedding for JsonFilter {
    fn filter(&self, _: Place) -> &dyn Filter {
        match &self.subfilter {
            Some(filter) => &**filter,
            None => self,
        }
    }

    fn replace(
        &self,
        input: &str,
        site: &Site,
        content: &str,
        edits: &[Replacement],
    ) -> (Vec<Replacement>, Vec<Range<usize>>) {
        let span = site.span.clone();
        let edits = edits.iter();
        let edits: Vec<_> = edits
            .map(|edit| (edit.span.clone(), edit.text(content)))
            .collect();
        let quote = input.as_bytes()[span.start - 1];
        let escape_slashes = self.config.escape_forward_slashes;
        let value = text::replace(&input[span.clone()], quote, escape_slashes, &edits);
        let content = vec![ReplacementPart::Text(value)];
        (vec![Replacement { span, content }], Vec::new())
    }
}

impl Filter for JsonFilter {
    fn id(&self) -> &'static str {
        "okf_json"
    }

    fn mime_type(&self) -> &'static str {
        "application/json"
    }

    fn extract<'a>(
        &self,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        let subfilter = self
            .subfilter
            .as_deref()
            .map(|filter| filter as &dyn Filter);
        let mut extractor = Extractor::new(&self.config, &self.rules, subfilter, sink);
        parser::parse(input, &mut extractor)?;
        extractor.finish()
    }

    fn embedding(&self) -> Option<&dyn Embedding> {
        self.subfilter.as_ref().map(|_| self as &dyn Embedding)
    }

    fn encode(
        &self,
        input: &str,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
        output: &mut Output<'_>,
    ) {
        // The span is the inside of a string, so the byte before it is the quote.
        let quote = input.as_bytes()[unit.span.start - 1];
        let mut encoded = String::new();
        for part in target.parts() {
            match part {
                Part::Text(run) => {
                    encoded.clear();
                    text::encode(run, quote, self.config.escape_forward_slashes, &mut encoded);
                    output.push_str(&encoded);
                }
                Part::Code(code) if quote == b'\'' && code.code_type == FOUND_CODE_TYPE => {
                    output.push_code_as(code, text::requote);
                }
                // A code from the translated file, which may hold anything.
                Part::Code(code) if code.span.is_none() && !text::is_encoded(&code.data, quote) => {
                    encoded.clear();
                    let escape_slashes = self.config.escape_forward_slashes;
                    text::encode(&code.data, quote, escape_slashes, &mut encoded);
                    output.push_str(&encoded);
                }
                Part::Code(code) => output.push_code(code),
            }
        }
    }

    fn escaper<'d>(&self, _document: &'d str) -> Escaper<'d> {
        Box::new(|_, c| {
            let units = c.encode_utf16(&mut [0; 2]).to_vec();
            units.iter().map(|unit| format!("\\u{unit:04x}")).collect()
        })
    }
}
