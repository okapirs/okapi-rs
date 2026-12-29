//! The parts of an Office document: what each contains and how they refer to each other.
//!
//! Paths of parts are those of the ZIP entries, without a slash in front. Like Okapi, and
//! unlike the standard, this distinguishes upper and lower case in them.

use std::collections::HashMap;
use std::fmt;

use okapi_core::{Encoding, FilterError, InputError, decode};

use crate::xml::{XmlError, attribute, elements, required};
use crate::zip::{Archive, ZipError};

const CONTENT_TYPES: &str = "[Content_Types].xml";

/// How files of the Compound File Binary Format begin. Encrypted documents are in one,
/// and those of Office before 2007.
const COMPOUND_FILE: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";

/// The namespaces of relationship types, and the type of the one to the main part.
const NAMESPACES: [(&str, &str); 3] = [
    (
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        "/officeDocument",
    ),
    (
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
        "/officeDocument",
    ),
    (
        "http://schemas.microsoft.com/visio/2010/relationships",
        "/document",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageError {
    Zip(ZipError),
    /// The document is encrypted, or it is one of the old binary formats, such as DOC.
    EncryptedOrBinary,
    MissingPart(String),
    /// A part is not valid in its encoding.
    Encoding {
        part: String,
        error: InputError,
    },
    /// The XML of a part is malformed.
    Part {
        part: String,
        error: FilterError,
    },
    /// No relationship says which part is the main one.
    NoMainPart,
    /// The main part has a content type that is not one of an Office document.
    UnknownKind(String),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zip(error) => error.fmt(f),
            Self::EncryptedOrBinary => f.write_str(
                "the document is encrypted or in the binary format of Office before 2007",
            ),
            Self::MissingPart(part) => write!(f, "the document has no '{part}'"),
            Self::Encoding { part, error } => write!(f, "{part}: {error}"),
            Self::Part { part, error } => write!(f, "{part}: {error}"),
            Self::NoMainPart => f.write_str("this is not an Office document: no main part"),
            Self::UnknownKind(content_type) => {
                write!(f, "unsupported kind of document: '{content_type}'")
            }
        }
    }
}

impl std::error::Error for PackageError {}

impl From<ZipError> for PackageError {
    fn from(error: ZipError) -> Self {
        Self::Zip(error)
    }
}

type Result<T> = std::result::Result<T, PackageError>;

/// The program a document is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DocumentKind {
    Word,
    Excel,
    PowerPoint,
    Visio,
}

impl DocumentKind {
    /// The kind of document whose main part has this content type.
    pub fn of(content_type: &str) -> Option<Self> {
        let main = content_type.strip_prefix("application/vnd.")?;
        Some(match main {
            "openxmlformats-officedocument.wordprocessingml.document.main+xml"
            | "openxmlformats-officedocument.wordprocessingml.template.main+xml"
            | "ms-word.document.macroEnabled.main+xml"
            | "ms-word.template.macroEnabledTemplate.main+xml" => Self::Word,
            "openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
            | "openxmlformats-officedocument.spreadsheetml.template.main+xml"
            | "ms-excel.sheet.macroEnabled.main+xml"
            | "ms-excel.template.macroEnabled.main+xml" => Self::Excel,
            "openxmlformats-officedocument.presentationml.presentation.main+xml"
            | "openxmlformats-officedocument.presentationml.slideshow.main+xml"
            | "openxmlformats-officedocument.presentationml.template.main+xml"
            | "ms-powerpoint.presentation.macroEnabled.main+xml"
            | "ms-powerpoint.slideshow.macroEnabled.main+xml"
            | "ms-powerpoint.template.macroEnabled.main+xml" => Self::PowerPoint,
            "ms-visio.drawing.main+xml" | "ms-visio.drawing.macroEnabled.main+xml" => Self::Visio,
            _ => return None,
        })
    }
}

/// An Office document in memory.
#[derive(Debug, Clone)]
pub struct Package<'a> {
    archive: Archive<'a>,
    content_types: ContentTypes,
    kind: DocumentKind,
    main_part: String,
    namespace: &'static str,
}

/// The text of a part, with the encoding it has in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    pub encoding: Encoding,
}

impl Part {
    /// Reads a part that [`Self::into_bytes`] returned.
    pub(crate) fn from_bytes(name: &str, bytes: &[u8]) -> Result<Self> {
        let (text, encoding) = decode(bytes).map_err(|error| PackageError::Encoding {
            part: name.to_owned(),
            error,
        })?;
        let text = text.into_owned();
        Ok(Self { text, encoding })
    }

    /// The part as [`Package::replace`] needs it.
    pub fn into_bytes(self) -> Vec<u8> {
        // A part is never read in another encoding.
        self.encoding
            .encode_unicode(self.text)
            .unwrap_or_else(String::into_bytes)
    }
}

impl<'a> Package<'a> {
    pub fn new(input: &'a [u8]) -> Result<Self> {
        if input.starts_with(COMPOUND_FILE) {
            return Err(PackageError::EncryptedOrBinary);
        }
        let archive = Archive::new(input)?;
        let root = read_relationships(&archive, "")?;
        let (namespace, main_part) = NAMESPACES
            .iter()
            .find_map(|(namespace, main)| {
                let part = root.of_type(namespace, main).next()?;
                Some((*namespace, part.target.clone()))
            })
            .ok_or(PackageError::NoMainPart)?;
        if archive.find(&main_part).is_none() {
            return Err(PackageError::MissingPart(main_part));
        }
        let content_types = read_part(&archive, CONTENT_TYPES)?;
        let content_types =
            ContentTypes::parse(&content_types.text).map_err(malformed(CONTENT_TYPES))?;
        let main_type = content_types.of(&main_part);
        let kind = DocumentKind::of(main_type)
            .ok_or_else(|| PackageError::UnknownKind(main_type.to_owned()))?;
        Ok(Self {
            archive,
            content_types,
            kind,
            main_part,
            namespace,
        })
    }

    pub fn kind(&self) -> DocumentKind {
        self.kind
    }

    /// The path of the part that all others belong to, such as `word/document.xml`.
    pub fn main_part(&self) -> &str {
        &self.main_part
    }

    /// The namespace of the relationship types in this document. There is one for the
    /// usual documents and another for those that follow the standard strictly.
    pub fn namespace(&self) -> &'static str {
        self.namespace
    }

    /// The files in the document, in their order there. Not all of them are parts: there
    /// can be directories as well.
    pub fn archive(&self) -> &Archive<'a> {
        &self.archive
    }

    /// The names of all parts, each once. A broken archive can have several entries with a name,
    /// of which the last one counts.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        let entries = self.archive.entries().iter().enumerate();
        let parts = entries.map(|(index, entry)| (index, entry.name()));
        let parts = parts.filter(|(index, name)| self.archive.find(name) == Some(*index));
        parts.map(|(_, name)| name)
    }

    /// The content type of a part.
    pub fn content_type(&self, part: &str) -> &str {
        self.content_types.of(part)
    }

    /// The text of a part, which has to be XML in UTF-8, or in UTF-16 with a byte order
    /// mark. Okapi reads only UTF-8.
    pub fn read(&self, part: &str) -> Result<Part> {
        read_part(&self.archive, part)
    }

    /// The relationships of a part to others, none if it has no file for them. For those
    /// of the package itself, `part` is empty.
    pub fn relationships(&self, part: &str) -> Result<Relationships> {
        read_relationships(&self.archive, part)
    }

    /// The document with new content for some parts.
    pub fn replace(&self, parts: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let entry = |&(part, content)| match self.archive.find(part) {
            Some(entry) => Ok((entry, content)),
            None => Err(PackageError::MissingPart(part.to_owned())),
        };
        let changes = parts.iter().map(entry).collect::<Result<Vec<_>>>()?;
        Ok(self.archive.replace(&changes)?)
    }
}

fn read_part(archive: &Archive<'_>, part: &str) -> Result<Part> {
    let entry = archive.find(part);
    let entry = entry.ok_or_else(|| PackageError::MissingPart(part.to_owned()))?;
    let bytes = archive.read(entry)?;
    Part::from_bytes(part, &bytes)
}

fn malformed(part: &str) -> impl FnOnce((XmlError, &str)) -> PackageError {
    move |((at, message), xml)| PackageError::Part {
        part: part.to_owned(),
        error: FilterError::syntax_at(xml, at, message),
    }
}

/// The content types of all parts, from `[Content_Types].xml`.
#[derive(Debug, Clone, Default)]
struct ContentTypes {
    /// By the path with a slash in front.
    parts: HashMap<String, String>,
    extensions: HashMap<String, String>,
}

impl ContentTypes {
    fn parse(xml: &str) -> std::result::Result<Self, (XmlError, &str)> {
        let mut types = Self::default();
        elements(xml, |tag| {
            let (map, key) = match tag.local_name().as_ref() {
                b"Default" => (&mut types.extensions, "Extension"),
                b"Override" => (&mut types.parts, "PartName"),
                _ => return Ok(()),
            };
            let content_type = required(tag, "ContentType")?;
            // The first one counts.
            map.entry(required(tag, key)?).or_insert(content_type);
            Ok(())
        })
        .map_err(|error| (error, xml))?;
        Ok(types)
    }

    fn of(&self, part: &str) -> &str {
        let content_type = self.parts.get(&format!("/{part}")).or_else(|| {
            let extension = part
                .rsplit_once('.')
                .map_or(part, |(_, extension)| extension);
            self.extensions.get(extension)
        });
        content_type.map_or("application/octet-stream", String::as_str)
    }
}

/// How one part refers to others and to addresses outside the document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Relationships(Vec<Relationship>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    /// What the XML of the part calls it.
    pub id: String,
    /// A namespace, a slash and a name, such as `styles`.
    pub kind: String,
    /// The path of a part, or whatever address an external one has.
    pub target: String,
    pub is_external: bool,
}

impl Relationships {
    /// `base` is the directory of the part they belong to.
    fn parse<'x>(xml: &'x str, base: &str) -> std::result::Result<Self, (XmlError, &'x str)> {
        let mut relationships = Vec::new();
        elements(xml, |tag| {
            if tag.local_name().as_ref() != b"Relationship" {
                return Ok(());
            }
            let mode = attribute(tag, "TargetMode")?;
            let is_external = mode.is_some_and(|mode| mode != "Internal");
            let target = required(tag, "Target")?;
            relationships.push(Relationship {
                id: required(tag, "Id")?,
                kind: required(tag, "Type")?,
                target: match is_external {
                    true => target,
                    false => resolve(base, &target),
                },
                is_external,
            });
            Ok(())
        })
        .map_err(|error| (error, xml))?;
        Ok(Self(relationships))
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Relationship> {
        self.0.iter()
    }

    /// Those whose type is `name`, such as `/styles`, in `namespace`.
    pub fn of_type(&self, namespace: &str, name: &str) -> impl Iterator<Item = &Relationship> {
        self.iter()
            .filter(move |relationship| relationship.kind.strip_prefix(namespace) == Some(name))
    }
}

impl<'r> IntoIterator for &'r Relationships {
    type Item = &'r Relationship;
    type IntoIter = std::slice::Iter<'r, Relationship>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

fn read_relationships(archive: &Archive<'_>, part: &str) -> Result<Relationships> {
    let path = relationships_part(part);
    if archive.find(&path).is_none() {
        return Ok(Relationships::default());
    }
    let (base, _) = split(part);
    let xml = read_part(archive, &path)?.text;
    Relationships::parse(&xml, base).map_err(malformed(&path))
}

/// The path of the part with the relationships of `part`.
pub fn relationships_part(part: &str) -> String {
    let (directory, name) = split(part);
    match directory {
        "" => format!("_rels/{name}.rels"),
        _ => format!("{directory}/_rels/{name}.rels"),
    }
}

/// The directory and the name of a part.
fn split(part: &str) -> (&str, &str) {
    part.rsplit_once('/').unwrap_or(("", part))
}

/// The path that `target` means in the directory `base`.
fn resolve(base: &str, target: &str) -> String {
    let base = match target.starts_with('/') {
        true => "",
        false => base,
    };
    let mut path: Vec<&str> = Vec::new();
    for name in base.split('/').chain(target.split('/')) {
        match name {
            "" | "." => {}
            ".." if path.last().is_some_and(|last| *last != "..") => {
                path.pop();
            }
            name => path.push(name),
        }
    }
    path.join("/")
}
