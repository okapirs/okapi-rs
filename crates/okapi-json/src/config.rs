use okapi_core::{CodeFinder, FilterError, Params, Pattern};

/// The options of Okapi's `okf_json`, under the same meaning and defaults.
///
/// Rules are regular expressions matched against the key, or against the whole
/// path when `use_full_key_path` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Extract strings that have no key, such as list items.
    pub extract_standalone: bool,
    /// Extract every string with a key, except where `exceptions` matches.
    /// When off, extract only where it matches.
    pub extract_all_pairs: bool,
    pub exceptions: String,
    /// If set, decides alone what is extracted.
    pub extraction_rules: String,
    pub use_key_as_name: bool,
    pub use_full_key_path: bool,
    pub leading_slash: bool,
    pub escape_forward_slashes: bool,
    /// Values that become notes for the translator.
    pub note_rules: String,
    /// Values that name the units of their object.
    pub id_rules: String,
    /// Name units after all enclosing identifiers, not just the nearest.
    pub use_id_stack: bool,
    /// Values that become context information.
    pub meta_rules: String,
    /// Values that limit the length of the units of their object.
    pub max_width_rules: String,
    pub max_width_unit: String,
    /// Patterns to protect as inline codes. `None` turns the search off.
    pub code_finder_rules: Option<Vec<String>>,
    /// Okapi's name for the filter that reads the values, see
    /// [`JsonFilter::with_subfilter`](crate::JsonFilter::with_subfilter). It has no
    /// effect together with `code_finder_rules`.
    pub subfilter: String,
    /// Which values the subfilter reads. If empty, all.
    pub subfilter_rules: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            extract_standalone: false,
            extract_all_pairs: true,
            exceptions: String::new(),
            extraction_rules: String::new(),
            use_key_as_name: true,
            use_full_key_path: false,
            leading_slash: true,
            escape_forward_slashes: true,
            note_rules: String::new(),
            id_rules: String::new(),
            use_id_stack: false,
            meta_rules: String::new(),
            max_width_rules: String::new(),
            max_width_unit: String::new(),
            code_finder_rules: None,
            subfilter: String::new(),
            subfilter_rules: String::new(),
        }
    }
}

impl Config {
    /// Whether another filter is needed to read some values.
    pub fn uses_subfilter(&self) -> bool {
        !self.subfilter.is_empty() && self.code_finder_rules.is_none()
    }

    /// Reads an `okf_json@….fprm` file. Keys it does not mention keep their default.
    pub fn from_params(params: &Params) -> Result<Self, FilterError> {
        let default = Self::default();
        let flag = |key, default| params.boolean(key).unwrap_or(default);
        let text = |key| params.string(key).unwrap_or_default().to_owned();
        Ok(Self {
            extract_standalone: flag("extractIsolatedStrings", default.extract_standalone),
            extract_all_pairs: flag("extractAllPairs", default.extract_all_pairs),
            exceptions: text("exceptions"),
            extraction_rules: text("extractionRules"),
            use_key_as_name: flag("useKeyAsName", default.use_key_as_name),
            use_full_key_path: flag("useFullKeyPath", default.use_full_key_path),
            leading_slash: flag("useLeadingSlashOnKeyPath", default.leading_slash),
            escape_forward_slashes: flag("escapeForwardSlashes", default.escape_forward_slashes),
            note_rules: text("noteRules"),
            id_rules: text("idRules"),
            use_id_stack: flag("useIdStack", default.use_id_stack),
            meta_rules: text("genericMetaRules"),
            max_width_rules: text("maxwidthRules"),
            max_width_unit: text("maxwidthSizeUnit"),
            code_finder_rules: flag("useCodeFinder", false)
                .then(|| CodeFinder::rules_from_params(params, "codeFinderRules.")),
            subfilter: text("subfilter").trim().to_owned(),
            subfilter_rules: text("subfilterRules"),
        })
    }
}

/// The compiled rules of a [`Config`].
#[derive(Debug, Clone)]
pub struct Rules {
    pub exceptions: Option<Pattern>,
    pub extraction: Option<Pattern>,
    pub note: Option<Pattern>,
    pub id: Option<Pattern>,
    pub meta: Option<Pattern>,
    pub max_width: Option<Pattern>,
    pub code_finder: Option<CodeFinder>,
    pub subfilter: Option<Pattern>,
}

impl Rules {
    pub fn compile(config: &Config) -> Result<Self, FilterError> {
        let whole = |rule: &str| match rule.is_empty() {
            true => Ok(None),
            false => Pattern::whole(rule).map(Some),
        };
        Ok(Self {
            exceptions: match config.exceptions.is_empty() {
                true => None,
                false => Some(Pattern::find(&config.exceptions)?),
            },
            extraction: whole(&config.extraction_rules)?,
            note: whole(&config.note_rules)?,
            id: whole(&config.id_rules)?,
            meta: whole(&config.meta_rules)?,
            max_width: whole(&config.max_width_rules)?,
            subfilter: whole(&config.subfilter_rules)?,
            code_finder: config
                .code_finder_rules
                .as_deref()
                .map(CodeFinder::new)
                .transpose()?,
        })
    }

    /// Whether a value can say something about units that came before it.
    pub fn describe_units(&self) -> bool {
        self.note.is_some() || self.id.is_some() || self.meta.is_some() || self.max_width.is_some()
    }
}
