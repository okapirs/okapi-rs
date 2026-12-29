//! Microsoft Office documents (Office Open XML): DOCX, XLSX and PPTX.
//!
//! Such a document is a ZIP file, a [`Package`] of parts: XML files with the text, the
//! styles and the relationships between them, and images. This crate reads the package and
//! writes it back with changed parts. Everything that did not change keeps its bytes.
//!
//! [`WordFilter`] finds the texts of DOCX files, as Okapi's filter (`okf_openxml`) does, and
//! puts their translations back. [`WordConfig`] has its options, or reads them from a
//! configuration of Okapi. The few that are missing are an error if they are on.
//! [`ExcelFilter`] and [`ExcelConfig`] do the same for XLSX files, and [`PowerPointFilter`] and
//! [`PowerPointConfig`] for PPTX files.
//!
//! ```no_run
//! use okapi_openxml::{Package, PartEvent, WordFilter};
//!
//! let bytes = std::fs::read("letter.docx")?;
//! WordFilter::new("en").extract(&Package::new(&bytes)?, &mut |event| match event {
//!     PartEvent::StartPart(path) => println!("{path}"),
//!     PartEvent::TextUnit(unit) => println!("  {}: {}", unit.id, unit.source.text),
//!     // Only Excel documents have groups.
//!     PartEvent::StartGroup(_) | PartEvent::EndGroup => {}
//! })?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Extracting Word documents
//!
//! Text units, inline codes and their numbers match the original. It differs in this:
//!
//! - the characters U+E101 to U+E103, which Okapi uses for codes and loses, are text;
//! - some parts that Okapi fails on are accepted, for example with an attribute that is
//!   there twice in a tag that makes no difference for the text, with unknown colors, in
//!   UTF-16, or with styles that are based on each other;
//! - a property of the document inside another one, which no program writes, gives its
//!   own text, while Okapi can lose it;
//! - a document can have more codes if only its styles use another prefix than `w` for the
//!   elements of Word;
//! - if a paragraph and its style have different lists, the text is that of the paragraph's
//!   own list, as Word shows it, while Okapi takes the one of the style. In the same way, the
//!   list of a style counts before that of the style it is based on, and that before the
//!   default of the document. If only the level is missing, or only the list, that comes from
//!   the next of them that has one. Okapi also overlooks the list of a last paragraph whose
//!   end was deleted, and fails if a list has no definition;
//! - only the lists of the document itself have texts. Okapi writes them into the glossary of a
//!   document as well, if that has lists of its own;
//! - a rule for codes that finds something that starts or ends inside of another code finds
//!   nothing there, while Okapi fails;
//! - if tracked changes are to be an error, all of them are. Okapi reads documents where only
//!   the end of a paragraph, a table row, the formatting of a run or a formula, or a list was
//!   inserted or deleted, or where the columns or formatting of a table or the last section of
//!   a paragraph changed. It also reads those with changes only in the copy of a text box for
//!   older programs;
//! - some documents are errors that no program writes, but that could take all of the time
//!   or memory: with paragraphs, fields, links, content controls and smart tags more than
//!   100 inside each other, with more than 1,000 attributes in a tag whose attributes
//!   matter, with more than 256 properties of a text or a style, or with styles whose
//!   combinations have more than 200,000.
//!
//! The parts of a document are read as a whole, one after another. That takes about ten times the memory
//! of the XML of a part, but it can be thirty times or more for a file that was made for that,
//! and 40 MB more for its styles. The size of the XML is known before it is read
//! ([`Entry::size`]), if there has to be a limit for files from strangers.
//!
//! # Extracting Excel documents
//!
//! All texts of cells belong to the part with the strings that cells share, even if a cell has
//! a string of its own. A string that several cells have is a unit for each of them, so that
//! each can have its own translation. Hidden worksheets, rows and columns have no units, and
//! neither do the results of formulas. The text of comments, charts and the properties of the
//! document comes after the cells.
//!
//! This gives the same units and groups as the original as well, with these differences:
//!
//! - the characters U+E101 to U+E103 are text here too;
//! - a comment whose text is not in a run, as some programs write it, has a unit whose identifier
//!   ends with `-text1` and so on. Okapi loses the text without a message;
//! - in a hidden worksheet, merged cells are hidden. If a formula shows other cells of
//!   it, Okapi has units for those that go over a row which is not in the file;
//! - in a string or comment that has text both in runs and next to them, which no program
//!   writes, all of it is text. Okapi makes a code of what is not in a run, or loses it. It
//!   also makes codes of comments of the XML between the runs;
//! - if a cell is in a row twice, the last one with text counts, and if a cell has more than
//!   one value, the first one does. Okapi takes the last number of a shared string, even one in
//!   an extension of the cell;
//! - two runs in a string look different if they give the same color in different ways, such as
//!   by its number in the theme and by its value. Okapi has no code between them;
//! - the name of a unit has the place of its cell in capital letters, and cells outside of any
//!   row have units too;
//! - some documents that Okapi fails on are accepted, for example with a CDATA section in a
//!   text without runs, with cells that do not say their place, without styles, with two
//!   sheets in the same part, or without the part with the headers of tracked changes;
//! - a cell with a string that is not there, or with no number for one, has no text, while
//!   Okapi fails;
//! - a document is an error if its cells have more than 1 GB of text, with the codes and the
//!   names of the worksheets. A small file can have that by sharing strings. The units come
//!   one by one, but a caller that keeps them all, or writes them into one XLIFF, needs a few
//!   times that.
//!
//! ## Options
//!
//! With the options for hidden cells, worksheets, rows and columns to leave out, colors, styles,
//! metadata, limits for the length of a translation, names of worksheets, drawings, diagrams,
//! links, codes, tracked changes and pairs of columns, the units are those of the original too. It
//! differs in this:
//!
//! - a color that is given by its number in the theme is the one that Excel shows. Okapi takes the
//!   first four in another order, so that it has black for white. It also gets lighter
//!   variants of a color wrong;
//! - a color says nothing about its transparency, as in Excel, while Okapi makes it darker by that.
//!   A color of the system (`indexed` 64, 65 or 81) is none that an option can name. Okapi takes
//!   it for black or white;
//! - colors that the workbook has in place of the usual ones count (`<indexedColors>`), as in
//!   Excel;
//! - the names of columns can be in lower case, both in the options and in cells with limits
//!   (`b:20`). Okapi has no such columns;
//! - the color of the text in a cell counts unless the text has runs or is a string of the cell's
//!   own. Okapi forgets it for some other cells too, if any cells have such a string. A color without a transparency
//!   (`FF0000`) counts as well;
//! - a cell style is found by its name even if other styles have none;
//! - a number is only a date if its format has letters for a day or a time that are not in a text
//!   (`"mm"`), a color (`[Red]`) or after a backslash;
//! - notes with metadata have their special characters escaped once, while Okapi writes `&amp;lt;`
//!   for `<`;
//! - in a hidden worksheet, the header of a column can come from a merged cell above it;
//! - formats that the styles do not have are no error, and neither is a value that is no number in
//!   a cell for one;
//! - the names of the worksheets in a template have units too. Okapi ignores the option there;
//! - if all cells with a string have one unit, its translation goes into all of them that are not
//!   left out. The others keep the text.
//!
//! ## Pairs of columns
//!
//! The options can name columns with texts, and for each of them the one for the translations.
//! The units are then those of the target columns, with the texts of the source columns, and the
//! source columns stay as they are. If the columns are joined, a text that is in the target
//! column already is the translation so far ([`TextUnit::target`](okapi_core::TextUnit::target)).
//! There are more differences here:
//!
//! - if the columns are joined, a text next to a number or the result of a formula is one to
//!   translate. Okapi takes the number for that of a string, so that the unit has the text of some
//!   other cell, or it has the text of the row before;
//! - if the columns are joined, a target column can be before its source;
//! - with the options for the formats of both columns, what is left out because of its row, column
//!   or worksheet stays so. Okapi has units for it;
//! - cells in hidden rows, columns or worksheets that a formula shows somewhere else have units.
//!   Okapi leaves out some of them;
//! - if a column is both a target and a source, its own texts go into its target. If the file
//!   has no cell there, Okapi goes on with the text that it just put there. If the columns are
//!   joined, it takes the text of a merged cell for its own source;
//! - if several options for the same worksheet name a target or a source again, the first pair
//!   with the target counts, and a source can have several targets. Okapi fails. In one option,
//!   a column that is there twice counts once in both programs;
//! - if the columns are joined and keep the formats of the target, the codes of a target without a
//!   source cell in its row start from 1. In Okapi, they can start from a higher number;
//! - the numbers of the groups for rows can differ if a target cell is left out because of its
//!   format and there is no source cell in its row.
//!
//! # Extracting PowerPoint documents
//!
//! The texts of masters and layouts come first, then those of the slides in the order they are
//! shown, and then notes, comments, charts, diagrams and the properties of the document, unless
//! the options say something else ([`PartOrder`]). Hidden slides and shapes have no units.
//!
//! These are the units of the original, with these differences:
//!
//! - the characters U+E101 to U+E103 are text here too;
//! - in a hidden group, everything is hidden, also after another group in it. Okapi forgets the
//!   outer group at the end of the inner one, so that it has units for hidden shapes. After that, it
//!   can leave out visible ones;
//! - the cells of a table get the formatting that the layout has for the same cell. Okapi goes on
//!   counting from the table before, so that later tables can have more codes or fewer;
//! - if a layout and its master give the same property of a text different values, that of the
//!   layout counts, as in PowerPoint. Okapi forgets it after the first use, so that equal slides
//!   can have different codes, and formatting inside of a text can get lost;
//! - with the options for the texts and numbers that charts copied from their workbook, some
//!   documents are accepted that Okapi fails on. Only the copy is translated and not the
//!   workbook in the document, so PowerPoint takes the old texts again when somebody edits the
//!   data. The option to remove these workbooks is missing (`removeEmbeddedExcel`), and an error
//!   if it is on;
//! - a number format or a path of a workbook with more than 1,000 characters is in no note.
//!
//! # Merging Word documents
//!
//! [`WordFilter::merge`] writes only the paragraphs whose translation differs from their
//! text, from the pieces that they had before. Everything else keeps its bytes, while Okapi
//! writes each part anew. For some documents, what Okapi writes is no well-formed XML.
//!
//! - A paragraph that is written again has the tracked changes in it accepted. The others
//!   keep theirs.
//! - In a translation, a line feed is a line break and a tab is a tab, unless the source has
//!   the same character.
//! - Codes can change their order. If the XML does not allow the order they have, they stay
//!   where the source has them, with the text in one piece
//!   ([`MisplacedCodes`](okapi_core::IssueKind::MisplacedCodes)). If there is no way to write
//!   a text, it stays as it is ([`NotWritten`](okapi_core::IssueKind::NotWritten)). Of
//!   590 documents from Okapi's repository, this happens in the three where text is inside of
//!   other text (`<w:t><w:r>`).
//! - If the end of a paragraph is deleted and there is a formula or such between the texts
//!   of the two, no code may say where that is. It then goes before the text, which is reported as
//!   `MisplacedCodes` too.
//! - Characters that XML cannot have are left out
//!   ([`LostCharacters`](okapi_core::IssueKind::LostCharacters)).
//! - For older programs, a text box is there a second time, and no text is extracted from
//!   this copy. If the text changes, the copy goes. It can stay if a link in the text box
//!   ends outside of it. A copy that is not in a run stays, and so does one with
//!   translations of its own, which some links in the text box cause.
//! - The language of the source becomes that of the target, in the styles and settings as
//!   well. If the new language has another script, the old one stays for the letters of its
//!   own script. Okapi removes the languages of the texts, so that Word uses its own for the
//!   spelling.
//! - If the direction of the text changes, paragraphs, tables and translated texts are marked
//!   for it, even those that say that they have the other direction, and get the bold, italics
//!   and size for their script. Unlike with Okapi, texts
//!   without a translation have no mark, and the text of a chart or diagram without an
//!   alignment gets none.
//! - A merge needs a different identifier for each unit. Like Okapi, the extraction can give
//!   two the same one, if text boxes are inside a text box without text.
//!
//! # Merging Excel documents
//!
//! [`ExcelFilter::merge`] changes only the cells, comments, charts and properties whose
//! translation differs from their text, and what depends on them:
//!
//! - If all cells with a string get the same translation, it changes in its place. Otherwise
//!   the translations are new strings after the others. Okapi writes a new list with a string
//!   for each cell.
//! - The header of a table is the name of its column, so the name changes with it: in the
//!   table, in formulas (`Sales[Price]`), names for formulas and slicers. The same goes for the
//!   fields of pivot tables, also in `GETPIVOTDATA`, unless some of them are computed from
//!   others. It does not apply to names in texts (`INDIRECT("Sales[Price]")`) and in sheets with
//!   macros, and a field with values keeps its name if the new one is that of another field.
//!   Okapi leaves the names for formulas as they are, and mixes up columns whose headers
//!   had the same text in different tables.
//! - With the name of a worksheet, everything changes that refers to it: formulas, also those of
//!   names, rules for cells and charts, links, controls and the data of pivot tables. This does
//!   not apply to names in texts (`INDIRECT("Sheet1!A1")`), macros and the list of worksheets in the
//!   properties of the file, which Excel writes itself. Okapi changes only the formulas of cells, and
//!   there without the quotes that a name with a space needs (`'My sheet'!A1`).
//! - Excel allows no name with more than 31 characters, with one of `: \ / ? * [ ]` or with an
//!   apostrophe at an end. The worksheet then keeps its name
//!   ([`NotWritten`](okapi_core::IssueKind::NotWritten)). If another one has the name, it gets a
//!   number ([`NumberAdded`](okapi_core::IssueKind::NumberAdded)).
//! - The options that the units were extracted with have to be the same. With options for rows to
//!   leave out or metadata, Okapi can put a text into another cell, and it escapes the
//!   addresses of links twice, so that those with a `&` lead nowhere.
//! - With pairs of columns, the source goes into the target columns even without a translation:
//!   texts, numbers, and formulas, for which a shared or array formula becomes a reference to the
//!   source (`=A1`). Of a formula with the target cell itself in it, only the result goes there,
//!   and it has no unit. If it needs that cell through another one, or through several worksheets
//!   (`Jan:Mar!B1`), they are computed in a circle.
//!   Other cells that share the formula of a replaced one get it as their own, or keep only their
//!   results if it has more than 8,192 characters or is broken. Those results have no units
//!   either. What the target has without a source goes, unless its cells keep their formats. If
//!   the columns are joined, only empty cells get the source, and all others that have no
//!   translation keep what they have. Okapi removes texts there if the cell next to them is not in the file. The header of
//!   a table always keeps a text.
//! - Two columns of a table cannot have the same name. The second one gets a number, as in
//!   Excel ([`NumberAdded`](okapi_core::IssueKind::NumberAdded)). A header without a text, or
//!   with more than 250 characters, stays as it was
//!   ([`NotWritten`](okapi_core::IssueKind::NotWritten)).
//! - The results of formulas in the file are still those of the old texts. Excel is told to
//!   compute them again when it opens the document.
//! - Codes and characters work as in Word documents. In cells and comments, a line feed is a
//!   line break. A translation has no phonetic guides.
//! - If the direction of the text changes, the first column of each worksheet goes to the
//!   other side, and so do cells whose style says that they have the direction of the source.
//! - The history of a shared workbook stays, with the old texts. Okapi removes it.
//!
//! # Merging PowerPoint documents
//!
//! [`PowerPointFilter::merge`] works like that for Word documents: it writes only the paragraphs
//! whose translation differs from their text, and codes and characters work in the same way.
//!
//! - Comments and the properties of a document can have the same identifiers. Units are therefore
//!   found by their part as well ([`Translations::repeated`](okapi_core::Translations::repeated)).
//! - If the direction of the text changes, all paragraphs and tables of a translated part are marked
//!   for it, unless they have it already. In PowerPoint, left is left in both directions, so a
//!   paragraph on the left goes to the right and the other way round. For that, the paragraph gets a
//!   side of its own if that comes from the layout or the master. What a style says about a level
//!   comes before what it says about all of them (`<a:defPPr>`). The columns of a text change
//!   their order as well. Shapes stay where they are.
//! - Hidden slides, and other parts that are left out, keep their language and direction.
//! - The addresses of links have their special characters escaped once. Okapi does it twice, so
//!   that those with a `&` lead nowhere.
//! - Next to the texts of a diagram, a document can have a finished drawing of it
//!   (`diagrams/drawing1.xml`). It keeps the old texts, here and with Okapi, in all kinds of
//!   documents. Programs that show it, such as LibreOffice, still show these.

mod block;
mod cell_styles;
mod chart_caches;
mod codes;
mod colors;
mod columns;
mod config;
mod dates;
mod document;
mod document_properties;
mod excel;
mod excel_config;
mod excel_merge;
mod formulas;
mod links;
mod locale;
mod merge;
mod metadata;
mod numbering;
mod package;
mod palette;
mod parser;
mod part;
mod powerpoint;
mod powerpoint_config;
mod properties;
mod ranges;
mod revisions;
mod shared_formulas;
mod sheet_names;
mod slide_styles;
mod source;
mod strings;
mod styles;
mod symbols;
mod tables;
mod tokens;
mod units;
mod word;
mod worksheet;
mod xml;
mod zip;

pub use config::{Selection, WordConfig};
pub use document::PartEvent;
pub use excel::ExcelFilter;
pub use excel_config::{ExcelConfig, WorksheetConfig};
pub use package::{
    DocumentKind, Package, PackageError, Part, Relationship, Relationships, relationships_part,
};
pub use powerpoint::PowerPointFilter;
pub use powerpoint_config::{PartOrder, PowerPointConfig};
pub use word::WordFilter;
pub use zip::{Archive, Entry, ZipError};
