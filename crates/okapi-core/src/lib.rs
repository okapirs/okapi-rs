//! The parts every filter shares: the resource model, the filter contract and
//! the merge that puts translations back into the original document.
//!
//! The model follows the Okapi Framework with one deliberate difference. Okapi
//! copies everything that is not translatable into skeleton objects. Here a text
//! unit records which byte range of the input it came from, so the skeleton is
//! simply the rest of the input: extraction does not copy it and merging returns
//! it untouched.

mod code_finder;
mod filter;
mod input;
mod language;
mod merge;
mod params;
mod pattern;
mod resource;

pub use code_finder::{CodeFinder, FOUND_CODE_TYPE};
pub use filter::{
    Checker, Embedding, Escaper, Event, Filter, FilterError, Replacement, ReplacementPart,
    extract_subdocument,
};
pub use input::{Encoding, InputError, decode, decode_as, encode};
pub use language::{is_right_to_left, language_tag, same_language};
pub use merge::{
    Edits, IssueKind, MergeIssue, MergeReport, Output, TranslatedUnit, Translations, merge,
};
pub use params::Params;
pub use pattern::{Pattern, PatternError};
pub use resource::{
    Code, CodeKind, CodeOrder, ContextGroup, Foreign, Group, GroupMeta, Note, Part, Place,
    Property, PropertyKind, ResourceId, Section, SectionParent, Site, Subdocument, SubdocumentId,
    TextFragment, TextUnit, UnitMeta,
};
