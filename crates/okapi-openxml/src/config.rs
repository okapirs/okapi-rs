//! The options of the filter.

use okapi_core::{CodeFinder, FilterError, Params};

/// The options of Okapi's `okf_openxml` for Word documents, with the same meaning and
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordConfig {
    /// The title, the author and such of the document.
    pub translate_properties: bool,
    pub translate_comments: bool,
    pub translate_headers_and_footers: bool,
    /// Also translate hidden text. If set, no style and no color excludes any text either.
    pub translate_hidden: bool,
    /// The names of pictures and shapes.
    pub translate_graphic_names: bool,
    /// Their descriptions.
    pub translate_graphic_descriptions: bool,
    /// The names of pictures that are not in the text, such as those in the drawings of a
    /// workbook. In Okapi, this is an option for PowerPoint.
    pub translate_picture_names: bool,
    /// Their descriptions.
    pub translate_picture_descriptions: bool,
    /// The identifiers of the styles to leave out, or the only ones to translate. That of a
    /// paragraph counts before that of its text.
    pub styles: Selection,
    /// The same for the colors that text is highlighted with. Text without one is left out
    /// if there are colors to translate.
    pub highlights: Selection,
    /// The colors of text to leave out.
    pub excluded_colors: Vec<String>,
    /// Whether tabs are part of the text, and not codes.
    pub tabs_are_text: bool,
    /// The character that stands for a line break in the text. If there is none, line breaks
    /// are codes.
    pub line_break: Option<char>,
    /// Whether a hyphen that no line breaks at is a plain one, and not a code.
    pub hyphens_are_text: bool,
    /// Whether to leave out marks where a word can be divided.
    pub ignore_soft_hyphens: bool,
    /// The fields whose results are text, by the first word of their code.
    pub translated_fields: Vec<String>,
    /// The texts of numbered lists, such as `Chapter %1`, if a paragraph has them.
    pub translate_numbering: bool,
    /// The addresses of links to places outside of the document.
    pub translate_link_addresses: bool,
    /// Patterns for text that becomes a code.
    pub code_finder_rules: Vec<String>,
    /// Whether to read a document with tracked changes as if they were accepted. Otherwise
    /// it is an error.
    pub accept_revisions: bool,
    /// Whether to leave out formatting that a style has as well, and to take formatting that
    /// a whole paragraph has for that of the paragraph. That gives fewer codes.
    pub optimise_styles: bool,
    /// The texts that charts have from their workbook, such as the names of categories. In a
    /// presentation, only those of charts whose texts are translated.
    pub translate_chart_strings: bool,
    /// The numbers that they have from it, and their formats.
    pub translate_chart_numbers: bool,
}

/// Options that change which texts there are, or their codes.
const UNSUPPORTED: [&str; 3] = [
    "bPreferenceAggressiveCleanup",
    "ignoreWordFontColors",
    "preserveAsciiAndHighAnsiFontCategoriesOnDetection",
];

/// Some of all styles or colors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    AllExcept(Vec<String>),
    Only(Vec<String>),
}

impl Default for Selection {
    fn default() -> Self {
        Self::AllExcept(Vec::new())
    }
}

impl Selection {
    fn new(is_exclusion: bool, values: Vec<String>) -> Self {
        match is_exclusion {
            true => Self::AllExcept(values),
            false => Self::Only(values),
        }
    }

    /// Whether to leave out what `matches` says is one of the values.
    pub(crate) fn excludes(&self, matches: impl Fn(&str) -> bool) -> bool {
        let is_any = |values: &[String]| values.iter().any(|value| matches(value));
        match self {
            Self::AllExcept(values) => is_any(values),
            Self::Only(values) => !is_any(values),
        }
    }

    pub(crate) fn is_exclusion(&self) -> bool {
        matches!(self, Self::AllExcept(_))
    }
}

impl Default for WordConfig {
    fn default() -> Self {
        Self {
            translate_properties: true,
            translate_comments: true,
            translate_headers_and_footers: true,
            translate_hidden: false,
            translate_graphic_names: true,
            translate_graphic_descriptions: false,
            translate_picture_names: true,
            translate_picture_descriptions: false,
            styles: Selection::default(),
            highlights: Selection::default(),
            excluded_colors: Vec::new(),
            tabs_are_text: false,
            line_break: None,
            hyphens_are_text: false,
            ignore_soft_hyphens: false,
            translated_fields: vec!["HYPERLINK".to_owned()],
            translate_numbering: false,
            translate_link_addresses: false,
            code_finder_rules: Vec::new(),
            accept_revisions: true,
            optimise_styles: true,
            translate_chart_strings: false,
            translate_chart_numbers: false,
        }
    }
}

impl WordConfig {
    /// Reads an `okf_openxml@….fprm` file. Keys it does not mention keep their default.
    ///
    /// Some options of Okapi for Word documents are an error, since the texts would be others
    /// without them. Those for Excel and PowerPoint that Okapi applies to Word documents as well
    /// count here too.
    pub fn from_params(params: &Params) -> Result<Self, FilterError> {
        let is_set = |key: &&&str| params.boolean(key) == Some(true);
        let mut unsupported = UNSUPPORTED.iter().find(is_set).copied();
        if params.integer("fontMappings.number").unwrap_or(0) > 0 {
            unsupported = Some("fontMappings");
        }
        let subfilter = params.string("subfilter").unwrap_or_default();
        if !subfilter.trim().is_empty() {
            unsupported = Some("subfilter");
        }
        if let Some(option) = unsupported {
            let message = format!("the option '{option}' of okf_openxml");
            return Err(FilterError::Unsupported(message));
        }
        let default = Self::default();
        let flag = |key: &str, default| params.boolean(key).unwrap_or(default);
        // The name of the option in older versions.
        let names = params.boolean("bPreferenceTranslateWordExcludeGraphicMetaData");
        let names = names.map_or(default.translate_graphic_names, |excluded| !excluded);
        let line_break = params.string("sPreferenceLineSeparatorReplacement");
        let line_break = line_break.and_then(|text| text.chars().next());
        // An option for one kind of document counts for all.
        let hidden = ["Word", "Powerpoint", "Excel"];
        let hidden = hidden.map(|kind| format!("bPreferenceTranslate{kind}Hidden"));
        let excludes = |kind| flag(&format!("bPreferenceTranslate{kind}ExcludeColors"), false);
        let excluded_colors = match (excludes("Excel"), excludes("Word")) {
            (true, _) => params.list("tsExcelExcludedColors", "ccc"),
            (_, true) => params.list("tsWordExcludedColors", "yyy"),
            _ => Vec::new(),
        };
        let mut translated_fields = default.translated_fields;
        translated_fields.extend(params.list("tsComplexFieldDefinitionsToExtract", "cfd"));
        Ok(Self {
            translate_properties: flag(
                "bPreferenceTranslateDocProperties",
                default.translate_properties,
            ),
            translate_comments: flag("bPreferenceTranslateComments", default.translate_comments),
            translate_headers_and_footers: flag(
                "bPreferenceTranslateWordHeadersFooters",
                default.translate_headers_and_footers,
            ),
            translate_hidden: hidden.iter().any(|key| flag(key, false)),
            translate_graphic_names: flag("translateWordGraphicName", names),
            translate_graphic_descriptions: flag(
                "translateWordGraphicDescription",
                default.translate_graphic_descriptions,
            ),
            translate_picture_names: flag(
                "translatePowerpointGraphicName",
                default.translate_picture_names,
            ),
            translate_picture_descriptions: flag(
                "translatePowerpointGraphicDescription",
                default.translate_picture_descriptions,
            ),
            styles: Selection::new(
                flag("bInExcludeMode", true),
                params.list("tsExcludeWordStyles", "sss"),
            ),
            highlights: Selection::new(
                flag("bInExcludeHighlightMode", true),
                params.list("tsWordHighlightColors", "hlt"),
            ),
            excluded_colors,
            tabs_are_text: flag("bPreferenceAddTabAsCharacter", default.tabs_are_text),
            line_break: flag("bPreferenceAddLineSeparatorAsCharacter", false)
                .then_some(line_break.unwrap_or('\n')),
            hyphens_are_text: flag(
                "bPreferenceReplaceNoBreakHyphenTag",
                default.hyphens_are_text,
            ),
            ignore_soft_hyphens: flag(
                "bPreferenceIgnoreSoftHyphenTag",
                default.ignore_soft_hyphens,
            ),
            translated_fields,
            translate_numbering: flag(
                "translateWordNumberingLevelText",
                default.translate_numbering,
            ),
            translate_link_addresses: flag(
                "bExtractExternalHyperlinks",
                default.translate_link_addresses,
            ),
            translate_chart_strings: flag(
                "translatePowerpointCachedChartStrings",
                default.translate_chart_strings,
            ),
            translate_chart_numbers: flag(
                "translatePowerpointCachedChartNumbers",
                default.translate_chart_numbers,
            ),
            code_finder_rules: match flag("useCodeFinder", false) {
                true => CodeFinder::rules_from_params(params, "codeFinderRules."),
                false => Vec::new(),
            },
            accept_revisions: flag(
                "bPreferenceAutomaticallyAcceptRevisions",
                default.accept_revisions,
            ),
            optimise_styles: flag("allowWordStyleOptimisation", default.optimise_styles),
        })
    }
}
