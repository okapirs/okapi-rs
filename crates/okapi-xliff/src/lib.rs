//! XLIFF 1.2, written the way Okapi's `XLIFFWriter` does and read back for merging.

mod reader;
mod writer;

pub use reader::{ReadError, read};
pub use writer::{Options, Writer, extract};
