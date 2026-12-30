//! XLIFF 1.2, written the way Okapi's `XLIFFWriter` does and read back for merging, and
//! [`XliffFilter`] for documents that are XLIFF themselves.

mod filter;
mod reader;
mod writer;

pub use filter::{TranslatedXliff, XliffConfig, XliffFilter};
pub use reader::{ReadError, read};
pub use writer::{Options, Writer, extract};
