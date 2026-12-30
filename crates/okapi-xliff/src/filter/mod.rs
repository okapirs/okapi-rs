//! XLIFF 1.2 as a document to translate.

mod alternatives;
mod check;
mod config;
mod content;
mod document;
mod merge;
mod sdl;
mod text;
mod write;
mod xml;

use okapi_core::{FilterError, MergeReport};

pub use config::XliffConfig;
pub use merge::TranslatedXliff;

use crate::writer::{Options, Writer};
use document::{About, DocumentReader, Item, has_targets_in};
use write::Languages;

/// Okapi's XLIFF filter (`okf_xliff`), for documents that are XLIFF 1.2 themselves, also those of
/// Trados Studio, memoQ, Phrase and other tools.
///
/// It is not a [`Filter`](okapi_core::Filter), as the units already have targets, segments and
/// alternatives, which the new XLIFF shows as well. Units, codes, names and notes match the
/// original, but for these:
///
/// - metadata of the Internationalization Tag Set (ITS) is not carried over;
/// - an encoding in the XML declaration counts more than one that is given;
/// - a `<sub>` or a comment of Trados Studio in a `<seg-source>` or `<alt-trans>` has no effect
///   on the whitespace of the units after it;
/// - a `<mrk>` for a term or the like always has an end tag, also around codes whose ids are not
///   unique, where Okapi can write another code;
/// - a unit without a target shows its source there also if it has matches for single segments
///   (`<alt-trans mid="…">`), where Okapi shows empty segments;
/// - a `<target>` after a `<note>`, an `<alt-trans>` or another element also counts, where Okapi
///   shows the source, but not one inside of another element;
/// - whether the targets of a `<file>` are in the language to translate into is up to its own
///   `target-language`, which has to be the same code (`pl` and `pl-PL`, but not `pol`), where
///   Okapi can take that of the file before. If they are not, the source is shown instead, as
///   in Okapi;
/// - with [`XliffConfig::skip_unsegmented`], segments also count if their elements have a prefix;
/// - a unit whose only target is an empty one after an `<alt-trans>` has none.
///
/// A text with more than 6,127 codes is an error, as in Okapi, and so is a file that is not XLIFF
/// 1.x, is not well-formed or has units outside of any `<file>`.
///
/// A merge changes targets only, where Okapi writes the whole document again:
///
/// - targets that the translation does not change stay as they are, with their markup, and so
///   do segments of Trados Studio. Only changed ones get another state (`conf`), where Okapi gives
///   each segment that of the unit;
/// - segments stay where they are if the translation has them, also where Okapi joins them. Those
///   that it does not change stay as they are, too, unless codes are misplaced or a segment has
///   others in it, which the XLIFF shows one after another. If the translation has other segments,
///   that is reported as [`SegmentsChanged`](okapi_core::IssueKind::SegmentsChanged), but not if it
///   only adds those of the source that the target lacks;
/// - a code that the document does not have is left out, with
///   [`UnknownCode`](okapi_core::IssueKind::UnknownCode);
/// - if the codes of a translation cannot be nested as elements, they are written after its text,
///   with [`MisplacedCodes`](okapi_core::IssueKind::MisplacedCodes);
/// - comments, elements that are not XLIFF and the marks of comments in Trados Studio are lost in a
///   target that changes, but for those in its segments that stay as they are. They are in none of the texts.
#[derive(Debug, Clone, Default)]
pub struct XliffFilter {
    config: XliffConfig,
}

impl XliffFilter {
    pub const ID: &'static str = "okf_xliff";
    pub const MIME_TYPE: &'static str = "application/x-xliff+xml";

    pub fn new(config: XliffConfig) -> Self {
        Self { config }
    }

    /// Extracts a whole document to XLIFF.
    pub fn extract(&self, input: &str, options: Options<'_>) -> Result<String, FilterError> {
        let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
        let mut writer = Writer::with_capacity(input.len());
        let mut has_file = false;
        // For each open file, the language of its targets and whether they are the ones to read.
        let mut files = Vec::new();
        DocumentReader::new(input, &self.config).read(|item| {
            match item {
                Item::StartFile(file) => {
                    has_file = true;
                    let target = options.target_language.unwrap_or_default();
                    let has_targets = has_targets_in(&file, target);
                    let own_target = match &file.target_language {
                        Some(own) if !has_targets => okapi_core::language_tag(own),
                        _ => target.to_owned(),
                    };
                    files.push((own_target, has_targets));
                    writer.begin_file(Options {
                        original: &write::file_name(&file),
                        mime_type: file.data_type.as_deref().unwrap_or("x-undefined"),
                        ..options
                    });
                }
                Item::EndFile => {
                    files.pop();
                    writer.end_file();
                }
                Item::StartGroup(group) => write::start_group(&mut writer.output, &group),
                Item::EndGroup => writer.output.push_str("</group>\n"),
                Item::Unit(mut unit) => {
                    let (own_target, has_targets) = files.last().expect("units are in files");
                    if !has_targets {
                        // What is about it is in the same language.
                        unit.target = None;
                        unit.alternatives.clear();
                        unit.notes.retain(|note| note.about != Some(About::Target));
                    }
                    let languages = Languages {
                        source: options.source_language,
                        target: options.target_language,
                        own_target,
                    };
                    write::unit(&mut writer.output, &mut unit, languages);
                }
            }
            Ok(())
        })?;
        if !has_file {
            writer.start_file(options);
        }
        Ok(writer.finish())
    }

    /// Rebuilds `original` with the targets of a translated file.
    ///
    /// Everything but the targets that change is copied byte for byte. A unit without a target
    /// gets one after its source. Units that are not to be translated stay as they are, and so
    /// do those whose translation is empty.
    pub fn merge(
        &self,
        original: &str,
        translated: &TranslatedXliff<'_>,
    ) -> Result<(String, MergeReport), FilterError> {
        let text = original.strip_prefix('\u{FEFF}').unwrap_or(original);
        let (merged, report) = merge::merge(&self.config, text, translated)?;
        let mark = &original[..original.len() - text.len()];
        Ok((format!("{mark}{merged}"), report))
    }

    /// The encoding in the XML declaration of a document, in its own words.
    pub fn declared_encoding(document: &[u8]) -> Option<String> {
        const LONGEST: usize = 1000;
        let start = String::from_utf8_lossy(&document[..document.len().min(LONGEST)]);
        let start = start.trim_start_matches('\u{FEFF}');
        let declaration = start.strip_prefix("<?xml")?;
        let declaration = &declaration[..declaration.find("?>")?];
        let value = &declaration[declaration.find("encoding")? + "encoding".len()..];
        let value = value.trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        Some(value[1..].split(quote).next()?.to_owned())
    }
}
