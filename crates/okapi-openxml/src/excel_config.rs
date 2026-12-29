//! The options of the filter for Excel documents.

use std::collections::HashSet;

use okapi_core::{FilterError, Params, Pattern};

use crate::config::{Selection, WordConfig};
use crate::ranges::{Spans, column_number};

/// The options of Okapi's `okf_openxml` for Excel documents, with the same meaning and
/// defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcelConfig {
    /// The options that count for all kinds of documents: about properties of the document,
    /// comments, links, codes and tracked changes, and the colors of text to leave out.
    pub common: WordConfig,
    /// Also translate cells in hidden worksheets, rows and columns.
    pub translate_hidden: bool,
    /// Whether each cell has a unit of its own. Otherwise cells that share a string have one
    /// for all of them, and units are not in groups.
    pub translate_copies: bool,
    /// The names of the sheets. What refers to them changes with them.
    pub translate_sheet_names: bool,
    /// The texts in shapes, and the names and descriptions of pictures as `common` says.
    pub translate_drawings: bool,
    /// The texts in diagrams (SmartArt).
    pub translate_diagrams: bool,
    /// Patterns for the names of the cell styles to leave out, or the only ones to translate.
    /// They match the whole name.
    pub cell_styles: Selection,
    /// The colors of cells to leave out, whether of their background or of their text, by name
    /// or in hexadecimal.
    pub excluded_colors: Vec<String>,
    /// What is special in some worksheets.
    pub worksheets: Vec<WorksheetConfig>,
    /// Whether to leave out all worksheets that none of these is for.
    pub only_these_worksheets: bool,
    /// Whether metadata is in notes, and not in context groups.
    pub metadata_as_notes: bool,
    /// Whether to leave out all cells that are not in the target column for a source column.
    pub only_target_columns: bool,
    /// Whether the texts in target columns are translations of those in the source columns.
    /// Otherwise the texts of the source take their place. With one unit for all cells that
    /// share a string, they are texts of their own.
    pub join_columns: bool,
    /// Whether cells in target columns keep their formats, and do not take those of the source.
    pub keep_target_formats: bool,
    /// Whether the format of a cell in a source column says if its text is left out, and not
    /// that in the target column.
    pub use_source_formats: bool,
}

/// The options for worksheets with some names. A worksheet can have several of these.
///
/// Columns have names such as `AB`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorksheetConfig {
    /// A pattern for the whole name.
    pub name: String,
    /// The columns to translate into others.
    pub source_columns: Vec<String>,
    /// The columns that the translations are for, one for each of the source columns.
    pub target_columns: Vec<String>,
    /// How long the translations in each of the target columns can be, or in the source columns
    /// if there are no others: a number of characters, the name of a column with
    /// the numbers, or both, such as `D:20`.
    pub max_characters: Vec<String>,
    pub excluded_rows: Vec<u32>,
    pub excluded_columns: Vec<String>,
    /// Rows with headers, which say what the metadata is.
    pub metadata_rows: Vec<u32>,
    /// Columns with information about the texts in the same row.
    pub metadata_columns: Vec<String>,
}

impl Default for ExcelConfig {
    fn default() -> Self {
        Self {
            common: WordConfig::default(),
            translate_hidden: false,
            translate_copies: true,
            translate_sheet_names: false,
            translate_drawings: false,
            translate_diagrams: false,
            cell_styles: Selection::default(),
            excluded_colors: Vec::new(),
            worksheets: Vec::new(),
            only_these_worksheets: false,
            metadata_as_notes: false,
            only_target_columns: false,
            join_columns: false,
            keep_target_formats: false,
            use_source_formats: false,
        }
    }
}

impl ExcelConfig {
    /// Reads an `okf_openxml@….fprm` file. Keys it does not mention keep their default.
    pub fn from_params(params: &Params) -> Result<Self, FilterError> {
        let default = Self::default();
        let flag = |key, default| params.boolean(key).unwrap_or(default);
        let styles = params.groups("excelStyleConfigurations").into_iter();
        let styles = styles.map(|style| style.string("namePattern").unwrap_or_default().to_owned());
        let styles = styles.collect();
        let worksheets = params.groups("worksheetConfigurations");
        let worksheets = worksheets.iter().map(WorksheetConfig::from_params);
        Ok(Self {
            common: WordConfig::from_params(params)?,
            translate_hidden: flag("bPreferenceTranslateExcelHidden", default.translate_hidden),
            translate_copies: flag("translateExcelCellsCopied", default.translate_copies),
            translate_sheet_names: flag(
                "bPreferenceTranslateExcelSheetNames",
                default.translate_sheet_names,
            ),
            translate_drawings: flag(
                "bPreferenceTranslateExcelDrawings",
                default.translate_drawings,
            ),
            translate_diagrams: flag(
                "bPreferenceTranslateExcelDiagramData",
                default.translate_diagrams,
            ),
            cell_styles: match flag("excelStylesExcluded", true) {
                true => Selection::AllExcept(styles),
                false => Selection::Only(styles),
            },
            // For cells, Okapi has no option to turn these off.
            excluded_colors: params.list("tsExcelExcludedColors", "ccc"),
            worksheets: worksheets.collect::<Result<_, _>>()?,
            only_these_worksheets: flag(
                "extractExcelWorksheetsExplicitlySpecified",
                default.only_these_worksheets,
            ),
            metadata_as_notes: flag("extractExcelMetadataAsNotes", default.metadata_as_notes),
            only_target_columns: flag(
                "extractExcelCellsExplicitlySpecified",
                default.only_target_columns,
            ),
            join_columns: flag(
                "extractExcelSourceAndTargetColumnsJoined",
                default.join_columns,
            ),
            keep_target_formats: flag(
                "preserveExcelStylesInTargetColumns",
                default.keep_target_formats,
            ),
            use_source_formats: flag(
                "treatExcelSourceColumnStylesForExclusion",
                default.use_source_formats,
            ),
        })
    }
}

impl WorksheetConfig {
    fn from_params(params: &Params) -> Result<Self, FilterError> {
        let values = |key| {
            let values = params.string(key).unwrap_or_default().split(',');
            let values = values.map(|value| value.trim_matches(|c: char| c.is_ascii_whitespace()));
            values.filter(|value| !value.is_empty())
        };
        let texts = |key| values(key).map(str::to_owned).collect();
        let numbers = |key: &'static str| {
            let number = |value: &str| {
                let message = format!("the row '{value}' in the option '{key}' of okf_openxml");
                value.parse().map_err(|_| FilterError::Unsupported(message))
            };
            values(key).map(number).collect::<Result<_, _>>()
        };
        Ok(Self {
            name: params.string("namePattern").unwrap_or_default().to_owned(),
            source_columns: texts("sourceColumns"),
            target_columns: texts("targetColumns"),
            max_characters: texts("targetColumnsMaxCharacters"),
            excluded_rows: numbers("excludedRows")?,
            excluded_columns: texts("excludedColumns"),
            metadata_rows: numbers("metadataRows")?,
            metadata_columns: texts("metadataColumns"),
        })
    }
}

/// The options for worksheets with their patterns.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorksheetRules {
    list: Vec<(Pattern, WorksheetConfig)>,
    only_targets: bool,
}

/// The options for one worksheet.
#[derive(Debug, Default)]
pub(crate) struct SheetRules {
    /// Whether any of the options are for it.
    pub is_listed: bool,
    /// The source columns with their target columns, of which each is there once.
    pub pairs: Vec<(u32, u32)>,
    /// The only columns with texts to translate, if not all of them are.
    pub targets: Option<Vec<u32>>,
    pub excluded_rows: Spans,
    /// All that is not text to translate, also because of metadata.
    pub left_out_rows: Spans,
    pub left_out_columns: Spans,
    pub metadata_rows: Spans,
    /// The columns with metadata, and all of them together with those that have limits.
    pub metadata_columns: Spans,
    pub all_metadata_columns: Spans,
    /// How long the texts in a column can be.
    pub limits: Vec<(u32, String)>,
    /// The columns that say how long the texts in others can be.
    pub limit_columns: Vec<(u32, Vec<u32>)>,
}

/// The names of columns without those that are there already.
fn different(names: &[String]) -> impl Iterator<Item = &String> {
    let mut known = HashSet::new();
    let names = names.iter();
    names.filter(move |name| known.insert(column_number(name).ok_or(name.as_str())))
}

impl WorksheetRules {
    /// Whether cells of any worksheet can say something about others.
    pub fn have_metadata(&self) -> bool {
        self.list.iter().any(|(_, sheet)| {
            !sheet.metadata_rows.is_empty()
                || !sheet.metadata_columns.is_empty()
                || !sheet.max_characters.is_empty()
        })
    }

    pub fn new(config: &ExcelConfig) -> Result<Self, FilterError> {
        let list = config.worksheets.iter();
        let list = list.map(|sheet| Ok((Pattern::whole(&sheet.name)?, sheet.clone())));
        Ok(Self {
            list: list.collect::<Result<_, FilterError>>()?,
            only_targets: config.only_target_columns,
        })
    }

    /// All options for the worksheet with a name.
    pub fn of(&self, name: &str) -> SheetRules {
        let all = self
            .list
            .iter()
            .filter(|(pattern, _)| pattern.is_match(name));
        let all: Vec<&WorksheetConfig> = all.map(|(_, config)| config).collect();
        // The names can be there twice, which makes no difference.
        let limited = |config: &WorksheetConfig| {
            let columns = match config.target_columns.is_empty() {
                true => &config.source_columns,
                false => &config.target_columns,
            };
            different(columns).cloned().collect::<Vec<_>>()
        };
        let columns = |names: fn(&WorksheetConfig) -> &Vec<String>| {
            let names = all.iter().flat_map(move |config| names(config));
            names.filter_map(|name| column_number(name))
        };
        let rows = |rows: fn(&WorksheetConfig) -> &Vec<u32>| {
            let rows = all.iter().flat_map(move |config| rows(config));
            rows.map(|&row| (row, row))
        };
        let limited = all.iter().flat_map(|config| limited(config));
        let values = all.iter().flat_map(|config| &config.max_characters);
        let mut limits = Vec::new();
        let mut limit_columns: Vec<(u32, Vec<u32>)> = Vec::new();
        for (target, value) in limited.zip(values) {
            let Some(target) = column_number(&target) else {
                continue;
            };
            let has_digit = |text: &str| text.contains(|c: char| c.is_ascii_digit());
            let (column, number) = match value.split_once(':') {
                Some((column, _)) => (column, value[column.len() + 1..].to_owned()),
                None => (&**value, value.clone()),
            };
            if has_digit(value) {
                limits.push((target, number));
            }
            if let Some(column) = column_number(column) {
                match limit_columns.iter_mut().find(|(known, _)| *known == column) {
                    Some((_, targets)) => targets.push(target),
                    None => limit_columns.push((column, vec![target])),
                }
            }
        }
        // One can be in the options for some worksheets, and the other in those for more.
        let sources = all
            .iter()
            .flat_map(|config| different(&config.source_columns));
        let targets = all
            .iter()
            .flat_map(|config| different(&config.target_columns));
        let mut known = HashSet::new();
        let pairs = sources.zip(targets);
        let pairs = pairs.filter_map(|(source, target)| {
            let pair = (column_number(source)?, column_number(target)?);
            known.insert(pair.1).then_some(pair)
        });
        let pairs: Vec<(u32, u32)> = pairs.collect();
        let single = |column: u32| (column, column);
        let sources = pairs.iter().map(|(source, _)| single(*source));
        let of_limits = || limit_columns.iter().map(|(column, _)| single(*column));
        let metadata = || columns(|config| &config.metadata_columns).map(single);
        let excluded = columns(|config| &config.excluded_columns).map(single);
        let metadata_rows = || rows(|config| &config.metadata_rows);
        SheetRules {
            is_listed: !all.is_empty(),
            excluded_rows: rows(|config| &config.excluded_rows).collect(),
            left_out_rows: rows(|config| &config.excluded_rows)
                .chain(metadata_rows())
                .collect(),
            left_out_columns: excluded
                .chain(metadata())
                .chain(of_limits())
                .chain(sources)
                .collect(),
            targets: self
                .only_targets
                .then(|| pairs.iter().map(|(_, target)| *target).collect()),
            pairs: pairs
                .into_iter()
                .filter(|(source, target)| source != target)
                .collect(),
            metadata_rows: metadata_rows().collect(),
            metadata_columns: metadata().collect(),
            all_metadata_columns: metadata().chain(of_limits()).collect(),
            limits,
            limit_columns,
        }
    }
}

impl SheetRules {
    /// Whether there are cells that say something about others. Rows with headers alone count as
    /// well, as they have a number then.
    pub fn has_metadata(&self) -> bool {
        !self.all_metadata_columns.is_empty() || !self.metadata_rows.is_empty()
    }
}
