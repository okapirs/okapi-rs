use okapi_core::{FilterError, Params};

/// What [`XliffFilter`](super::XliffFilter) does, with the options of Okapi's configurations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XliffConfig {
    /// Whether units and groups without a name get their id as one (`fallbackToID`).
    pub fallback_to_id: bool,
    /// Whether all whitespace is part of the text, even without `xml:space="preserve"`
    /// (`preserveSpaceByDefault`).
    pub preserve_whitespace: bool,
    /// Whether the segments of a unit become one text (`ignoreInputSegmentation`).
    pub ignore_segmentation: bool,
    /// Whether a `<seg-source>` counts even if its text differs from that of the `<source>`
    /// (`alwaysUseSegSource`).
    pub always_use_seg_source: bool,
    /// Whether to leave out units without any segments (`skipNoMrkSegSource`).
    pub skip_unsegmented: bool,
    /// Whether a second unit with the same id gets that of its group in front
    /// (`forceUniqueIds`).
    pub force_unique_ids: bool,
    /// Whether units of memoQ have its GUIDs as their ids (`useMqSegmentGuidAsId`).
    pub use_memoq_guids: bool,
    /// Whether to read what Trados Studio says about the state of a segment, and to change it on
    /// a merge (`useSdlXliffWriter`).
    pub is_sdl: bool,
    /// The state that a translated segment gets in Trados Studio (`sdlSegConfValue`).
    pub sdl_state: Option<String>,
    /// Whether a merge leaves the `state` of targets as it is, whatever the translated file has
    /// (the opposite of `useTranslationTargetState`).
    pub keep_target_state: bool,
    /// Whether to translate units that are finished in Idiom WorldServer (the opposite of
    /// `iwsBlockFinished`).
    pub translate_finished: bool,
}

impl XliffConfig {
    /// Okapi's configuration `okf_xliff-sdl`, for SDLXLIFF files.
    pub fn sdl() -> Self {
        Self {
            preserve_whitespace: true,
            skip_unsegmented: true,
            is_sdl: true,
            sdl_state: Some("Translated".to_owned()),
            keep_target_state: true,
            ..Self::default()
        }
    }

    /// Reads a configuration of Okapi. Those with options that change the texts or the result of a
    /// merge in a way this filter does not know are errors. Options for how to write what a merge
    /// does not write have no effect, such as `escapeGT`.
    pub fn from_params(params: &Params) -> Result<Self, FilterError> {
        let is_set = |key: &str| params.boolean(key) == Some(true);
        let has_value = |key: &str| params.string(key).is_some_and(|value| !value.is_empty());
        let flags = [
            "useCodeFinder",
            "subAsTextUnit",
            "inlineCdata",
            "overrideTargetLanguage",
            "alwaysAddTargets",
            "allowEmptyTargets",
            "addAltTrans",
            "xtmAttributes",
            "useIwsXliffWriter",
            "iwsBlockLockStatus",
            "iwsBlockTmScore",
            "iwsBlockMultipleExact",
        ];
        let unknown = flags.into_iter().filter(|key| is_set(key));
        let values = [
            "cdataSubfilter",
            "pcdataSubfilter",
            "simplifierRules",
            "sdlSegLockedValue",
            "sdlSegOriginValue",
        ];
        let values = values.into_iter().filter(|key| has_value(key));
        let modes = ["outputSegmentationType", "targetStateMode"];
        let modes = modes
            .into_iter()
            .filter(|key| params.integer(key).is_some_and(|mode| mode != 0));
        if let Some(key) = unknown.chain(values).chain(modes).next() {
            return Err(FilterError::Unsupported(format!("{key} for XLIFF")));
        }
        Ok(Self {
            fallback_to_id: is_set("fallbackToID"),
            preserve_whitespace: is_set("preserveSpaceByDefault"),
            ignore_segmentation: is_set("ignoreInputSegmentation"),
            always_use_seg_source: is_set("alwaysUseSegSource"),
            skip_unsegmented: is_set("skipNoMrkSegSource"),
            force_unique_ids: is_set("forceUniqueIds"),
            use_memoq_guids: is_set("useMqSegmentGuidAsId"),
            is_sdl: is_set("useSdlXliffWriter"),
            sdl_state: params
                .string("sdlSegConfValue")
                .filter(|state| !state.is_empty())
                .map(str::to_owned),
            keep_target_state: params.boolean("useTranslationTargetState") == Some(false),
            translate_finished: params.boolean("iwsBlockFinished") == Some(false),
        })
    }
}
