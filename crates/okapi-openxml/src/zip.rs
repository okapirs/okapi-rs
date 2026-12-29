//! ZIP archives, read and changed without touching the entries that stay the same.
//!
//! Only what Office documents need: stored and deflated entries, no encryption, one
//! file. An entry can be replaced but not added or removed. ZIP64 is supported, except
//! that a replaced entry has to fit into the original format's 4 GB, and that no more than
//! 2 GB of an entry are read.
//!
//! Unlike Java, this refuses archives with something in front of them that the offsets do
//! not count, or between the directory and the end.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::ops::Range;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc, Decompress, FlushDecompress, Status};

const LOCAL_HEADER: u32 = 0x0403_4B50;
const CENTRAL_HEADER: u32 = 0x0201_4B50;
const END: u32 = 0x0605_4B50;
const ZIP64_END: u32 = 0x0606_4B50;
const ZIP64_LOCATOR: u32 = 0x0706_4B50;

const LOCAL_HEADER_LENGTH: usize = 30;
const CENTRAL_HEADER_LENGTH: usize = 46;
const END_LENGTH: usize = 22;
const ZIP64_END_LENGTH: usize = 56;
const ZIP64_LOCATOR_LENGTH: usize = 20;

/// The id of the extra field with the numbers that do not fit into 32 bits.
const ZIP64_EXTRA: u16 = 1;
/// Says in a 32-bit field that the number is in the ZIP64 structures.
const ELSEWHERE: u64 = 0xFFFF_FFFF;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;

const ENCRYPTED_FLAG: u16 = 1;
const UTF8_FLAG: u16 = 1 << 11;

/// The longest content to read, which is also what fits into an array of Java.
const MAX_SIZE: u64 = i32::MAX as u64;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ZipError {
    /// There is no directory of entries at the end, so this is not a ZIP file, or only
    /// the beginning of one.
    NotZip,
    /// The structures of the archive contradict each other.
    Malformed(&'static str),
    /// The content of an entry is damaged.
    Damaged(String),
    /// An entry is encrypted, or compressed in an unusual way.
    Unsupported(String),
    /// The changed archive is over 4 GB, an entry over 2 GB, or there is no memory for it.
    TooLarge,
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotZip => f.write_str("this is not a complete ZIP file"),
            Self::Malformed(what) => write!(f, "the ZIP file is malformed: {what}"),
            Self::Damaged(name) => write!(f, "'{name}' is damaged in the ZIP file"),
            Self::Unsupported(name) => {
                write!(f, "'{name}' is encrypted or has an unsupported compression")
            }
            Self::TooLarge => f.write_str("the ZIP file or a part of it is too large"),
        }
    }
}

impl std::error::Error for ZipError {}

type Result<T> = std::result::Result<T, ZipError>;

/// A ZIP archive in memory.
#[derive(Debug, Clone)]
pub struct Archive<'a> {
    input: &'a [u8],
    entries: Vec<Entry<'a>>,
    by_name: HashMap<Cow<'a, str>, usize>,
    /// The central directory: one header for each entry, after all the entries.
    directory: Range<usize>,
    /// The fields after the directory that change when an entry's length does.
    trailer: Vec<(Field, Subject)>,
}

/// What a field after the directory is about.
#[derive(Debug, Clone, Copy)]
enum Subject {
    DirectoryStart,
    DirectoryLength,
    /// Where the ZIP64 end record starts, which was here.
    Zip64End(usize),
}

/// One file or directory in an [`Archive`].
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    name: Cow<'a, str>,
    method: u16,
    flags: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    /// Where the local header is, and the field that says so.
    start: usize,
    start_field: Field,
    /// The entry's header in the central directory.
    header: Range<usize>,
}

impl Entry<'_> {
    /// The path, with `/` between its parts. A directory ends with one.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The length of the content.
    pub fn size(&self) -> u64 {
        self.size
    }
}

/// A number in the archive that depends on the lengths of the entries.
#[derive(Debug, Clone, Copy)]
struct Field {
    at: usize,
    /// Whether it has 8 bytes and not 4.
    wide: bool,
}

impl Field {
    fn narrow(at: usize) -> Self {
        Self { at, wide: false }
    }

    fn wide(at: usize) -> Self {
        Self { at, wide: true }
    }

    fn read(self, input: &[u8]) -> Result<u64> {
        match self.wide {
            true => number::<8>(input, self.at).map(u64::from_le_bytes),
            false => u32_at(input, self.at).map(u64::from),
        }
    }

    /// Writes to `output`, where `to` is what `from` is in the input.
    fn write(self, output: &mut [u8], from: usize, to: usize, value: usize) -> Result<()> {
        let at = self.at - from + to;
        match self.wide {
            true => output[at..at + 8].copy_from_slice(&(value as u64).to_le_bytes()),
            false => output[at..at + 4].copy_from_slice(&narrow(value)?.to_le_bytes()),
        }
        Ok(())
    }
}

const TRUNCATED: ZipError = ZipError::Malformed("a header is cut off");
const OVERLAP: ZipError = ZipError::Malformed("entries overlap");

fn number<const N: usize>(input: &[u8], at: usize) -> Result<[u8; N]> {
    let bytes = input.get(at..).and_then(|rest| rest.first_chunk());
    bytes.copied().ok_or(TRUNCATED)
}

fn u16_at(input: &[u8], at: usize) -> Result<u16> {
    number(input, at).map(u16::from_le_bytes)
}

fn u32_at(input: &[u8], at: usize) -> Result<u32> {
    number(input, at).map(u32::from_le_bytes)
}

fn position(value: u64) -> Result<usize> {
    usize::try_from(value).map_err(|_| TRUNCATED)
}

/// A number for a 32-bit field.
fn narrow(value: usize) -> Result<u32> {
    match u32::try_from(value) {
        Ok(value) if u64::from(value) != ELSEWHERE => Ok(value),
        _ => Err(ZipError::TooLarge),
    }
}

impl<'a> Archive<'a> {
    /// Reads the directory of an archive. The entries themselves are read when needed.
    pub fn new(input: &'a [u8]) -> Result<Self> {
        let end = find_end(input).ok_or(ZipError::NotZip)?;
        let zip64 = zip64_end(input, end);
        let mut trailer = Vec::new();
        let mut resolve = |narrow, wide, subject| {
            let field = Field::narrow(narrow);
            let value = field.read(input)?;
            match zip64 {
                Some((_, record)) if value == ELSEWHERE => Field::wide(record + wide).read(input),
                _ => {
                    trailer.push((field, subject));
                    Ok(value)
                }
            }
        };
        let length = position(resolve(end + 12, 40, Subject::DirectoryLength)?)?;
        let start = position(resolve(end + 16, 48, Subject::DirectoryStart)?)?;
        let directory = match start.checked_add(length) {
            Some(directory_end) => start..directory_end,
            None => return Err(TRUNCATED),
        };
        match zip64 {
            // Some programs write the ZIP64 structures without a need, and with more than
            // 65,535 entries only their number has to be there. Then the fields are in both
            // places.
            Some((locator, record))
                if record == directory.end
                    && record + ZIP64_END_LENGTH + ZIP64_LOCATOR_LENGTH <= end =>
            {
                trailer.extend([
                    (Field::wide(record + 40), Subject::DirectoryLength),
                    (Field::wide(record + 48), Subject::DirectoryStart),
                    (locator, Subject::Zip64End(record)),
                ]);
            }
            None if directory.end == end => {}
            // Other programs could find another directory here.
            _ => return Err(ZipError::Malformed("the directory is not before the end")),
        }

        let mut entries = Vec::new();
        let mut by_name = HashMap::new();
        let mut at = directory.start;
        while at < directory.end {
            let entry = Entry::read(&input[..directory.end], at)?;
            at = entry.header.end;
            // Java, and so Okapi, also takes the last of entries with the same name.
            by_name.insert(entry.name.clone(), entries.len());
            entries.push(entry);
        }
        Ok(Self {
            input,
            entries,
            by_name,
            directory,
            trailer,
        })
    }

    /// The entries in the order of the directory.
    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }

    /// The place in [`Archive::entries`] of the entry called `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// The content of an entry.
    ///
    /// # Panics
    ///
    /// If there is no entry with this number.
    pub fn read(&self, entry: usize) -> Result<Vec<u8>> {
        let entry = &self.entries[entry];
        let unsupported = || ZipError::Unsupported(entry.name.to_string());
        let damaged = || ZipError::Damaged(entry.name.to_string());
        if entry.flags & ENCRYPTED_FLAG != 0 {
            return Err(unsupported());
        }
        if entry.size > MAX_SIZE {
            return Err(ZipError::TooLarge);
        }
        let data = &self.input[self.data(entry)?];
        let content = match entry.method {
            STORED => data.to_vec(),
            DEFLATED => inflate(data, entry.size as usize)?.ok_or_else(damaged)?,
            _ => return Err(unsupported()),
        };
        match content.len() as u64 == entry.size && checksum(&content) == entry.crc {
            true => Ok(content),
            false => Err(damaged()),
        }
    }

    /// Where the compressed content of an entry is.
    fn data(&self, entry: &Entry<'_>) -> Result<Range<usize>> {
        let entries = &self.input[..self.directory.start];
        if u32_at(entries, entry.start)? != LOCAL_HEADER {
            return Err(ZipError::Malformed("an entry is not where it should be"));
        }
        let name = usize::from(u16_at(entries, entry.start + 26)?);
        let extra = usize::from(u16_at(entries, entry.start + 28)?);
        let start = entry.start + LOCAL_HEADER_LENGTH + name + extra;
        match start.checked_add(position(entry.compressed)?) {
            Some(end) if end <= entries.len() => Ok(start..end),
            _ => Err(TRUNCATED),
        }
    }

    /// The archive with new content for some entries, each given by its place in
    /// [`Archive::entries`]. If an entry is given twice, the last content counts.
    ///
    /// The bytes of all other entries are copied, so without changes this returns the
    /// input. A changed entry keeps its name, date, attributes and place. An archive with
    /// overlapping entries cannot be changed at all.
    ///
    /// # Panics
    ///
    /// If there is no entry with one of the numbers.
    pub fn replace(&self, changes: &[(usize, &[u8])]) -> Result<Vec<u8>> {
        if changes.is_empty() {
            return Ok(self.input.to_vec());
        }
        let mut contents = vec![None; self.entries.len()];
        for (entry, content) in changes {
            contents[*entry] = Some(*content);
        }
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        order.sort_by_key(|&entry| self.entries[entry].start);

        // Whatever is between two entries, such as the lengths some programs write after
        // the content, belongs to the first of them.
        let mut output = Vec::with_capacity(self.input.len());
        let start_of = |i: usize| match order.get(i) {
            // An entry that is not before the directory is an error, but a later one.
            Some(&entry) => self.entries[entry].start.min(self.directory.start),
            None => self.directory.start,
        };
        output.extend_from_slice(&self.input[..start_of(0)]);
        let mut placed = vec![Placed::default(); self.entries.len()];
        for (i, &number) in order.iter().enumerate() {
            let entry = &self.entries[number];
            let next = start_of(i + 1);
            let data = self.data(entry)?;
            if data.end > next {
                return Err(OVERLAP);
            }
            placed[number].start = output.len();
            match contents[number] {
                None => output.extend_from_slice(&self.input[entry.start..next]),
                Some(content) => {
                    let header = &self.input[entry.start..data.start];
                    let packed = Packed::new(content, entry)?;
                    packed.write_local(header, &mut output);
                    placed[number].packed = Some(packed);
                }
            }
        }

        let start = output.len();
        for (entry, placed) in self.entries.iter().zip(&placed) {
            let header = &self.input[entry.header.clone()];
            match &placed.packed {
                Some(packed) => packed.write_central(header, placed.start, &mut output)?,
                None => {
                    let (from, to) = (entry.header.start, output.len());
                    output.extend_from_slice(header);
                    let field = entry.start_field;
                    field.write(&mut output, from, to, placed.start)?;
                }
            }
        }
        let (from, to) = (self.directory.end, output.len());
        output.extend_from_slice(&self.input[from..]);
        for (field, subject) in &self.trailer {
            let value = match subject {
                Subject::DirectoryStart => start,
                Subject::DirectoryLength => to - start,
                Subject::Zip64End(at) => at - from + to,
            };
            field.write(&mut output, from, to, value)?;
        }
        Ok(output)
    }
}

impl<'a> Entry<'a> {
    /// Reads the header at `at` in the directory.
    fn read(input: &'a [u8], at: usize) -> Result<Self> {
        if u32_at(input, at)? != CENTRAL_HEADER {
            return Err(ZipError::Malformed(
                "the directory has something else in it",
            ));
        }
        let name_at = at + CENTRAL_HEADER_LENGTH;
        let extra_at = name_at + usize::from(u16_at(input, at + 28)?);
        let comment_at = extra_at + usize::from(u16_at(input, at + 30)?);
        let end = comment_at + usize::from(u16_at(input, at + 32)?);
        if end > input.len() {
            return Err(TRUNCATED);
        }

        // The numbers in the extra field are only those that are missing here, in this order.
        let mut wide = zip64_extra(input, extra_at..comment_at);
        let mut resolve = |at| {
            let field = Field::narrow(at);
            if field.read(input)? != ELSEWHERE {
                return Ok(field);
            }
            match &mut wide {
                Some(range) if range.len() >= 8 => {
                    let field = Field::wide(range.start);
                    range.start += 8;
                    Ok(field)
                }
                // Then it is just a large number.
                _ => Ok(field),
            }
        };
        let size = resolve(at + 24)?.read(input)?;
        let compressed = resolve(at + 20)?.read(input)?;
        let start_field = resolve(at + 42)?;
        Ok(Self {
            // Names that are not UTF-8 are in an old code page. Office does not use them.
            name: String::from_utf8_lossy(&input[name_at..extra_at]),
            flags: u16_at(input, at + 8)?,
            method: u16_at(input, at + 10)?,
            crc: u32_at(input, at + 16)?,
            compressed,
            size,
            start: position(start_field.read(input)?)?,
            start_field,
            header: at..end,
        })
    }
}

/// Where the last structure of the archive starts.
fn find_end(input: &[u8]) -> Option<usize> {
    let last = input.len().checked_sub(END_LENGTH)?;
    // A comment of up to 64 KB can follow.
    let first = last.saturating_sub(usize::from(u16::MAX));
    (first..=last).rev().find(|&at| {
        let comment = u16_at(input, at + 20).unwrap_or(u16::MAX);
        u32_at(input, at) == Ok(END) && at + END_LENGTH + usize::from(comment) <= input.len()
    })
}

/// The ZIP64 end record, if it counts: the field that says where it is, and its place.
/// `end` is where the usual end record starts. Something in the directory can look like a
/// ZIP64 one. Like Java, this ignores it if it contradicts the usual one.
fn zip64_end(input: &[u8], end: usize) -> Option<(Field, usize)> {
    let locator = end.checked_sub(ZIP64_LOCATOR_LENGTH)?;
    let field = Field::wide(locator + 8);
    let record = usize::try_from(field.read(input).ok()?).ok()?;
    if u32_at(input, locator) != Ok(ZIP64_LOCATOR) || u32_at(input, record) != Ok(ZIP64_END) {
        return None;
    }
    let count = u64::from(u16_at(input, end + 10).ok()?);
    let wide = |at| Field::wide(record + at).read(input).ok();
    let agrees = (count == u64::from(u16::MAX) || wide(32)? == count)
        && [(12, 40), (16, 48)].into_iter().all(|(narrow, at)| {
            let narrow = Field::narrow(end + narrow).read(input).ok();
            narrow == Some(ELSEWHERE) || narrow == wide(at)
        });
    agrees.then_some((field, record))
}

/// The fields in `range`: the id and place of each, and the place of its content.
fn extra_fields(
    input: &[u8],
    range: Range<usize>,
) -> impl Iterator<Item = (u16, Range<usize>, Range<usize>)> {
    let input = &input[..range.end];
    let mut at = range.start;
    std::iter::from_fn(move || {
        let id = u16_at(input, at).ok()?;
        let content = at + 4;
        let end = content + usize::from(u16_at(input, at + 2).ok()?);
        let field = (id, at..end, content..end);
        at = end;
        (end <= input.len()).then_some(field)
    })
}

/// The content of the ZIP64 field, if there is one.
fn zip64_extra(input: &[u8], extra: Range<usize>) -> Option<Range<usize>> {
    extra_fields(input, extra)
        .find(|(id, ..)| *id == ZIP64_EXTRA)
        .map(|(_, _, content)| content)
}

fn checksum(content: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(content);
    crc.sum()
}

/// The content of a deflated entry, or `None` if it does not have the length it should have.
fn inflate(data: &[u8], size: usize) -> Result<Option<Vec<u8>>> {
    // One more byte, to see whether the content is longer.
    let limit = size + 1;
    let mut content = Vec::new();
    let mut inflater = Decompress::new(false);
    loop {
        // The size can be wrong, so it does not decide how much memory to take at once.
        let more = content.len().max(data.len().saturating_mul(8)).max(1 << 12);
        let more = more.min(limit - content.len());
        content
            .try_reserve_exact(more)
            .map_err(|_| ZipError::TooLarge)?;
        let rest = &data[inflater.total_in() as usize..];
        let before = content.len();
        match inflater.decompress_vec(rest, &mut content, FlushDecompress::None) {
            Ok(Status::StreamEnd) => return Ok(Some(content)),
            Ok(_) if content.len() > before && content.len() < limit => {}
            _ => return Ok(None),
        }
    }
}

/// Where an entry is in the changed archive.
#[derive(Default, Clone)]
struct Placed<'c> {
    start: usize,
    /// The new content, if it has any.
    packed: Option<Packed<'c>>,
}

/// The new content of an entry, with the fields that both of its headers have.
#[derive(Clone)]
struct Packed<'c> {
    data: Cow<'c, [u8]>,
    /// Flags, then the method.
    kind: [u8; 4],
    /// Checksum, compressed length and length.
    numbers: [u8; 12],
}

impl<'c> Packed<'c> {
    fn new(content: &'c [u8], entry: &Entry<'_>) -> Result<Self> {
        let (method, data) = match entry.method {
            STORED => (STORED, Cow::Borrowed(content)),
            _ => {
                let output = Vec::with_capacity(content.len() / 4);
                let mut encoder = DeflateEncoder::new(output, Compression::default());
                let data = encoder.write_all(content).and_then(|()| encoder.finish());
                let data = data.expect("writing to memory does not fail");
                (DEFLATED, Cow::Owned(data))
            }
        };
        let flags = entry.flags & UTF8_FLAG;
        let mut kind = [0; 4];
        kind[..2].copy_from_slice(&flags.to_le_bytes());
        kind[2..].copy_from_slice(&method.to_le_bytes());
        let mut numbers = [0; 12];
        numbers[..4].copy_from_slice(&checksum(content).to_le_bytes());
        numbers[4..8].copy_from_slice(&narrow(data.len())?.to_le_bytes());
        numbers[8..].copy_from_slice(&narrow(content.len())?.to_le_bytes());
        Ok(Self {
            data,
            kind,
            numbers,
        })
    }

    /// Writes the entry with its header, which was `header`.
    fn write_local(&self, header: &[u8], output: &mut Vec<u8>) {
        let name = LOCAL_HEADER_LENGTH + usize::from(u16::from_le_bytes([header[26], header[27]]));
        let extra = without_zip64(header, name..header.len());
        output.extend_from_slice(&header[..6]);
        output.extend_from_slice(&self.kind);
        output.extend_from_slice(&header[10..14]);
        output.extend_from_slice(&self.numbers);
        output.extend_from_slice(&header[26..28]);
        output.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        output.extend_from_slice(&header[LOCAL_HEADER_LENGTH..name]);
        output.extend_from_slice(&extra);
        output.extend_from_slice(&self.data);
    }

    /// Writes the header for the directory, which was `header`. The entry is at `start`.
    fn write_central(&self, header: &[u8], start: usize, output: &mut Vec<u8>) -> Result<()> {
        let name = CENTRAL_HEADER_LENGTH + usize::from(u16_at(header, 28)?);
        let comment = name + usize::from(u16_at(header, 30)?);
        let extra = without_zip64(header, name..comment);
        output.extend_from_slice(&header[..8]);
        output.extend_from_slice(&self.kind);
        output.extend_from_slice(&header[12..16]);
        output.extend_from_slice(&self.numbers);
        output.extend_from_slice(&header[28..30]);
        output.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        output.extend_from_slice(&header[32..42]);
        output.extend_from_slice(&narrow(start)?.to_le_bytes());
        output.extend_from_slice(&header[CENTRAL_HEADER_LENGTH..name]);
        output.extend_from_slice(&extra);
        output.extend_from_slice(&header[comment..]);
        Ok(())
    }
}

/// The extra fields in `range`, except for the ZIP64 one: the new numbers are all in the
/// header itself.
fn without_zip64(header: &[u8], range: Range<usize>) -> Vec<u8> {
    let mut output = Vec::with_capacity(range.len());
    let mut copied = range.start;
    for (id, field, _) in extra_fields(header, range.clone()) {
        if id == ZIP64_EXTRA {
            output.extend_from_slice(&header[copied..field.start]);
            copied = field.end;
        }
    }
    output.extend_from_slice(&header[copied..range.end]);
    output
}
