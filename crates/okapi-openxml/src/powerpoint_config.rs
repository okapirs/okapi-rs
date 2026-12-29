//! The options of the filter for PowerPoint documents.

use okapi_core::{FilterError, Params};

use crate::config::WordConfig;

/// The options of Okapi's `okf_openxml` for PowerPoint documents, with the same meaning and
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerPointConfig {
    /// The options that count for all kinds of documents: about properties of the document,
    /// comments, pictures, links and codes.
    pub common: WordConfig,
    /// Also translate hidden slides and shapes.
    pub translate_hidden: bool,
    pub translate_notes: bool,
    /// The texts of masters and of the layouts that slides have.
    pub translate_masters: bool,
    /// Whether to leave out those that only say what goes into a shape, such as `Click to edit
    /// Master title style`.
    pub ignore_placeholders: bool,
    pub translate_charts: bool,
    /// The texts in diagrams (SmartArt).
    pub translate_diagrams: bool,
    /// The numbers of the only slides to translate, from 1. The notes, comments and such of
    /// others are left out too.
    pub slides: Option<Vec<u32>>,
    pub order: PartOrder,
}

/// Which parts come together with the slide that they belong to. The others come after all
/// slides, in the order of the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartOrder {
    /// Whether the properties of the document come first.
    pub properties: bool,
    /// The addresses of links.
    pub links: bool,
    pub diagrams: bool,
    pub charts: bool,
    pub notes: bool,
    pub comments: bool,
}

impl Default for PowerPointConfig {
    fn default() -> Self {
        Self {
            common: WordConfig::default(),
            translate_hidden: false,
            translate_notes: true,
            translate_masters: true,
            ignore_placeholders: false,
            translate_charts: true,
            translate_diagrams: true,
            slides: None,
            order: PartOrder::default(),
        }
    }
}

impl PowerPointConfig {
    /// Reads an `okf_openxml@….fprm` file. Keys it does not mention keep their default.
    pub fn from_params(params: &Params) -> Result<Self, FilterError> {
        let default = Self::default();
        let flag = |key, default| params.boolean(key).unwrap_or(default);
        if flag("removeEmbeddedExcel", false) {
            let message = "the option 'removeEmbeddedExcel' of okf_openxml";
            return Err(FilterError::Unsupported(message.to_owned()));
        }
        let mut common = WordConfig::from_params(params)?;
        // Older files have the same option for all kinds of documents.
        common.translate_properties = flag(
            "translatePowerpointDocProperties",
            common.translate_properties,
        );
        common.translate_comments = flag("translatePowerpointComments", common.translate_comments);
        let after_slides = flag("bReorderPowerpointNotesAndComments", false);
        let slides = params.list("tsPowerpointIncludedSlideNumbers", "sln");
        let slides = slides.iter().filter_map(|number| number.parse().ok());
        Ok(Self {
            common,
            translate_hidden: flag(
                "bPreferenceTranslatePowerpointHidden",
                default.translate_hidden,
            ),
            translate_notes: flag(
                "bPreferenceTranslatePowerpointNotes",
                default.translate_notes,
            ),
            translate_masters: flag(
                "bPreferenceTranslatePowerpointMasters",
                default.translate_masters,
            ),
            ignore_placeholders: flag(
                "bPreferenceIgnorePlaceholdersInPowerpointMasters",
                default.ignore_placeholders,
            ),
            translate_charts: flag("translatePowerpointCharts", default.translate_charts),
            translate_diagrams: flag("translatePowerpointDiagramData", default.translate_diagrams),
            slides: flag("bPreferencePowerpointIncludedSlideNumbersOnly", false)
                .then(|| slides.collect()),
            order: PartOrder {
                properties: flag("reorderPowerpointDocProperties", false),
                links: flag("reorderPowerpointRelationships", false),
                diagrams: flag("reorderPowerpointDiagramData", false),
                charts: flag("reorderPowerpointCharts", false),
                notes: flag("bPreferenceReorderPowerpointNotes", after_slides),
                comments: flag("reorderPowerpointComments", after_slides),
            },
        })
    }
}
