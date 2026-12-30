use std::fmt::{self, Display, Write};

use okapi_core::{
    CodeKind, Event, Filter, FilterError, GroupMeta, Part, TextFragment, TextUnit, UnitMeta,
};

/// Describes the document an XLIFF file is made from.
#[derive(Debug, Clone, Copy)]
pub struct Options<'o> {
    /// The name of the document.
    pub original: &'o str,
    pub source_language: &'o str,
    /// Without a target language no `<target>` is written.
    pub target_language: Option<&'o str>,
    pub mime_type: &'o str,
    pub encoding: &'o str,
    /// The filter configuration file, if not the default.
    pub config_id: Option<&'o str>,
}

/// Extracts a whole document to XLIFF.
pub fn extract(
    filter: &dyn Filter,
    input: &str,
    options: Options<'_>,
) -> Result<String, FilterError> {
    let mut writer = Writer::with_capacity(input.len() * 3);
    writer.start_file(options);
    filter.extract(input, &mut |event| writer.write(&event))?;
    Ok(writer.finish())
}

/// Builds an XLIFF document from events. What belongs to a document comes after
/// [`Writer::start_file`], which has to be called at least once, as XLIFF without any
/// `<file>` is not valid.
///
/// In debug builds, the methods panic if it was not.
pub struct Writer {
    pub(crate) output: String,
    source_start: String,
    target_start: Option<String>,
    open_files: usize,
}

const START: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<xliff version=\"1.2\" xmlns=\"urn:oasis:names:tc:xliff:document:1.2\"",
    " xmlns:okp=\"okapi-framework:xliff-extensions\"",
    " xmlns:its=\"http://www.w3.org/2005/11/its\"",
    " xmlns:itsxlf=\"http://www.w3.org/ns/its-xliff/\" its:version=\"2.0\">\n",
);

impl Default for Writer {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let mut output = String::with_capacity(START.len() + capacity);
        output.push_str(START);
        Self {
            output,
            source_start: String::new(),
            target_start: None,
            open_files: 0,
        }
    }

    /// Goes on with another document, or another part of one.
    pub fn start_file(&mut self, options: Options<'_>) {
        self.end_file();
        self.begin_file(options);
    }

    /// Starts a file, in another one if that has not ended.
    pub(crate) fn begin_file(&mut self, options: Options<'_>) {
        self.open_files += 1;
        let output = &mut self.output;
        output.push_str("<file");
        attribute(output, "original", options.original);
        attribute(output, "source-language", options.source_language);
        if let Some(language) = options.target_language {
            attribute(output, "target-language", language);
        }
        let data_type = match options.mime_type {
            "text/html" | "html" => "html",
            "text/xml" | "xml" => "xml",
            other if other.starts_with("x-") => other,
            other => &format!("x-{other}"),
        };
        attribute(output, "datatype", data_type);
        attribute(output, "okp:inputEncoding", options.encoding);
        if let Some(config) = options.config_id {
            attribute(output, "okp:configId", config);
        }
        output.push_str(">\n<body>\n");

        let start = |element: &str, language: &str| {
            let mut tag = format!("<{element}");
            attribute(&mut tag, "xml:lang", language);
            tag + ">"
        };
        self.source_start = start("source", options.source_language);
        self.target_start = options
            .target_language
            .map(|language| start("target", language));
    }

    fn check_file(&self) {
        debug_assert!(!self.source_start.is_empty(), "start_file comes first");
    }

    pub(crate) fn end_file(&mut self) {
        if self.open_files > 0 {
            self.open_files -= 1;
            self.output.push_str("</body>\n</file>\n");
        }
    }

    pub fn write(&mut self, event: &Event<'_>) {
        self.check_file();
        match event {
            Event::StartGroup(group) => {
                self.output.push_str("<group");
                identifier(&mut self.output, &group.id);
                if let Some(name) = group.name.as_deref().filter(|name| !name.is_empty()) {
                    attribute(&mut self.output, "resname", name);
                }
                self.output.push_str(">\n");
                if let Some(meta) = &group.meta {
                    self.group_meta(meta);
                }
            }
            Event::EndGroup => self.output.push_str("</group>\n"),
            Event::TextUnit(unit) => self.write_unit(unit),
            Event::StartSubdocument(document) => {
                self.output.push_str("<group");
                identifier(&mut self.output, &document.id());
                let name = format!("sub-filter:{}", document.name);
                attribute(&mut self.output, "resname", &name);
                self.output.push_str(">\n");
            }
            Event::EndSubdocument => self.output.push_str("</group>\n"),
            Event::Property(_) | Event::DocumentPart => {}
        }
    }

    pub fn finish(mut self) -> String {
        self.check_file();
        self.end_file();
        self.output.push_str("</xliff>\n");
        self.output
    }

    pub fn write_unit(&mut self, unit: &TextUnit<'_>) {
        self.check_file();
        let output = &mut self.output;
        output.push_str("<trans-unit");
        identifier(output, &unit.id);
        if let Some(name) = unit.name.as_deref().filter(|name| !name.is_empty()) {
            attribute(output, "resname", name);
        }
        let meta = unit.meta.as_deref();
        if let Some(meta) = meta {
            sizes(output, meta);
        }
        if let Some(unit_type) = unit.unit_type.as_deref().filter(|t| !t.is_empty()) {
            resource_type(output, unit_type);
        }
        if unit.preserve_whitespace {
            output.push_str(" xml:space=\"preserve\"");
        }
        output.push_str(">\n");

        output.push_str(&self.source_start);
        let content_start = output.len();
        fragment(output, &unit.source);
        let content = content_start..output.len();
        output.push_str("</source>\n");
        if let Some(target_start) = &self.target_start {
            output.push_str(target_start);
            match &unit.target {
                Some(target) => fragment(output, target),
                // As in Okapi, it starts out as a copy of the source.
                None => output.extend_from_within(content),
            }
            output.push_str("</target>\n");
        }
        if let Some(meta) = meta {
            self.meta(meta);
        }
        self.output.push_str("</trans-unit>\n");
    }

    fn meta(&mut self, meta: &UnitMeta) {
        let output = &mut self.output;
        if !meta.context.is_empty() {
            context_group(output, None, &meta.context);
        }
        for note in &meta.notes {
            output.push_str("<note");
            if note.annotates_source {
                attribute(output, "annotates", "source");
            }
            if let Some(from) = &note.from {
                attribute(output, "from", from);
            }
            output.push('>');
            escape(output, &note.text, Escape::Content);
            output.push_str("</note>\n");
        }
    }

    fn group_meta(&mut self, meta: &GroupMeta) {
        let output = &mut self.output;
        if let Some(group) = &meta.context {
            context_group(output, Some(&group.name), &group.context);
        }
        for note in &meta.notes {
            output.push_str("<note>");
            escape(output, note, Escape::Context);
            output.push_str("</note>\n");
        }
    }
}

/// Writes how large a translation can be, or has to be.
fn sizes(output: &mut String, meta: &UnitMeta) {
    let sizes = [
        ("minwidth", &meta.min_width),
        ("maxwidth", &meta.max_width),
        ("minheight", &meta.min_height),
        ("maxheight", &meta.max_height),
    ];
    let mut has_any = false;
    for (name, size) in sizes {
        if let Some(size) = size {
            attribute(output, name, size);
            has_any = true;
        }
    }
    if has_any {
        let size_unit = meta.size_unit.as_deref().unwrap_or("pixel");
        attribute(output, "size-unit", size_unit);
    }
}

fn context_group(output: &mut String, name: Option<&str>, context: &[(String, String)]) {
    output.push_str("<context-group");
    if let Some(name) = name {
        attribute(output, "name", name);
    }
    output.push('>');
    for (name, value) in context {
        output.push_str("<context context-type=\"");
        escape(output, &context_type(name), Escape::ContextType);
        output.push_str("\">");
        escape(output, value, Escape::Context);
        output.push_str("</context>");
    }
    output.push_str("</context-group>\n");
}

/// Types XLIFF does not define need an `x-` prefix.
pub(crate) fn context_type(name: &str) -> String {
    let standard = [
        "database",
        "element",
        "elementtitle",
        "linenumber",
        "numparams",
        "paramnotes",
        "record",
        "recordtitle",
        "sourcefile",
    ];
    match standard.contains(&name) || name.starts_with("x-") {
        true => name.to_owned(),
        false => format!("x-{name}"),
    }
}

/// The types XLIFF defines, in order; others need an `x-` prefix.
const RESOURCE_TYPES: &[&str] = &[
    "auto3state",
    "autocheckbox",
    "autoradiobutton",
    "bedit",
    "bitmap",
    "button",
    "caption",
    "cell",
    "checkbox",
    "checkboxmenuitem",
    "checkedlistbox",
    "colorchooser",
    "combobox",
    "comboboxexitem",
    "comboboxitem",
    "component",
    "contextmenu",
    "ctext",
    "cursor",
    "datetimepicker",
    "defpushbutton",
    "dialog",
    "dlginit",
    "edit",
    "file",
    "filechooser",
    "fn",
    "font",
    "footer",
    "frame",
    "grid",
    "groupbox",
    "header",
    "heading",
    "hedit",
    "hscrollbar",
    "icon",
    "iedit",
    "keywords",
    "label",
    "linklabel",
    "list",
    "listbox",
    "listitem",
    "ltext",
    "menu",
    "menubar",
    "menuitem",
    "menuseparator",
    "message",
    "monthcalendar",
    "numericupdown",
    "panel",
    "popupmenu",
    "pushbox",
    "pushbutton",
    "radio",
    "radiobuttonmenuitem",
    "rcdata",
    "row",
    "rtext",
    "scrollpane",
    "separator",
    "shortcut",
    "spinner",
    "splitter",
    "state3",
    "statusbar",
    "string",
    "tabcontrol",
    "table",
    "textbox",
    "togglebutton",
    "toolbar",
    "tooltip",
    "trackbar",
    "tree",
    "uri",
    "userbutton",
    "usercontrol",
    "var",
    "versioninfo",
    "vscrollbar",
    "window",
];

/// Writes the attribute for the type of a unit.
pub(crate) fn resource_type(output: &mut String, unit_type: &str) {
    let known = unit_type.starts_with("x-") || RESOURCE_TYPES.binary_search(&unit_type).is_ok();
    output.push_str(match known {
        true => " restype=\"",
        false => " restype=\"x-",
    });
    escape(output, unit_type, Escape::Attribute);
    output.push('"');
}

fn fragment(output: &mut String, fragment: &TextFragment<'_>) {
    for part in fragment.parts() {
        match part {
            Part::Text(run) => escape(output, run, Escape::Content),
            Part::Code(code) => {
                let (element, position) = match (code.kind, code.paired) {
                    (CodeKind::Placeholder, _) => ("ph", ""),
                    (CodeKind::Open, true) => ("bpt", ""),
                    (CodeKind::Close, true) => ("ept", ""),
                    (CodeKind::Open, false) => ("it", " pos=\"open\""),
                    (CodeKind::Close, false) => ("it", " pos=\"close\""),
                };
                let _ = write!(output, "<{element} id=\"{}\"{position}>", code.id);
                escape(output, &code.data, Escape::Code);
                let _ = write!(output, "</{element}>");
            }
        }
    }
}

fn identifier(output: &mut String, id: &dyn Display) {
    struct Escaped<'o>(&'o mut String);
    impl Write for Escaped<'_> {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            escape(self.0, text, Escape::Attribute);
            Ok(())
        }
    }
    output.push_str(" id=\"");
    let _ = write!(Escaped(output), "{id}");
    output.push('"');
}

pub(crate) fn attribute(output: &mut String, name: &str, value: &str) {
    output.push(' ');
    output.push_str(name);
    output.push_str("=\"");
    escape(output, value, Escape::Attribute);
    output.push('"');
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Escape {
    Content,
    /// The data of a code, where every line end becomes a line feed.
    Code,
    Attribute,
    /// Okapi writes what is known about a group with another encoder, which escapes more.
    Context,
    ContextType,
}

/// Bytes that may need escaping. 0xEF starts U+FFFE and U+FFFF, which XML forbids,
/// and 0xC2 starts the no-break space.
const SUSPECT: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0;
    while byte < 0x20 {
        table[byte] = true;
        byte += 1;
    }
    table[b'<' as usize] = true;
    table[b'>' as usize] = true;
    table[b'&' as usize] = true;
    table[b'"' as usize] = true;
    table[0xEF] = true;
    table[0xC2] = true;
    table
};

pub(crate) fn escape(output: &mut String, text: &str, mode: Escape) {
    let bytes = text.as_bytes();
    let context = matches!(mode, Escape::Context | Escape::ContextType);
    let mut copied = 0;
    let mut position = 0;
    while let Some(ahead) = bytes[position..]
        .iter()
        .position(|&byte| SUSPECT[byte as usize])
    {
        let at = position + ahead;
        position = at + 1;
        let mut length = 1;
        let replacement = match bytes[at] {
            b'<' => "&lt;",
            b'&' => "&amp;",
            // Only the sequence `]]>` is a problem; Okapi looks at one bracket.
            b'>' if context || (at > 0 && bytes[at - 1] == b']') => "&gt;",
            b'"' if matches!(mode, Escape::Attribute | Escape::ContextType) => "&quot;",
            b'\t' if mode == Escape::Attribute => "&#9;",
            b'\n' if mode == Escape::Attribute => "&#10;",
            b'\r' if mode == Escape::Code => match bytes.get(at + 1) {
                Some(b'\n') => "",
                _ => "\n",
            },
            b'\r' => "&#13;",
            b'\t' | b'\n' | b'>' | b'"' => continue,
            0xC2 if context && bytes.get(at + 1) == Some(&0xA0) => {
                length = 2;
                "&#x00a0;"
            }
            0xC2 => continue,
            0xEF if !matches!(bytes[at..], [_, 0xBF, 0xBE | 0xBF, ..]) => continue,
            0xEF => {
                length = 3;
                "\u{FFFD}"
            }
            _ => "\u{FFFD}",
        };
        output.push_str(&text[copied..at]);
        output.push_str(replacement);
        copied = at + length;
        position = copied;
    }
    output.push_str(&text[copied..]);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use okapi_core::{ContextGroup, Group};

    use super::*;

    fn escaped(text: &str, mode: Escape) -> String {
        let mut output = String::new();
        escape(&mut output, text, mode);
        output
    }

    #[test]
    fn unknown_types_get_a_prefix() {
        assert!(RESOURCE_TYPES.is_sorted());
        for (unit_type, expected) in [("label", "label"), ("x-a", "x-a"), ("td", "x-td")] {
            let mut output = String::new();
            resource_type(&mut output, unit_type);
            assert_eq!(output, format!(" restype=\"{expected}\""));
        }
    }

    #[test]
    fn identifiers_are_escaped() {
        let mut writer = Writer::new();
        writer.start_file(Options {
            original: "a",
            source_language: "en",
            target_language: None,
            mime_type: "text/html",
            encoding: "UTF-8",
            config_id: None,
        });
        let id = okapi_core::ResourceId::named("a\"<b>&");
        writer.write_unit(&TextUnit::new(id, TextFragment::plain("c"), 0..1));
        let xliff = writer.finish();
        let expected = "<trans-unit id=\"a&quot;&lt;b>&amp;\"";
        assert!(xliff.contains(expected), "{xliff}");
    }

    #[test]
    fn groups_and_units_can_have_information() {
        let mut writer = Writer::new();
        writer.start_file(Options {
            original: "a",
            source_language: "en",
            target_language: None,
            mime_type: "text/html",
            encoding: "UTF-8",
            config_id: None,
        });
        let start = writer.output.len();
        let context = ContextGroup {
            name: "rows".to_owned(),
            context: vec![("a <b>\"".to_owned(), "1 & 2\u{a0}>".to_owned())],
        };
        writer.write(&Event::StartGroup(Group {
            id: okapi_core::ResourceId::named("g"),
            name: None,
            meta: Some(Box::new(GroupMeta {
                context: Some(context),
                notes: vec!["1 & 2\u{a0}>".to_owned()],
            })),
        }));
        let mut unit = TextUnit::new(
            okapi_core::ResourceId::named("u"),
            TextFragment::plain("c"),
            0..1,
        );
        unit.meta = Some(Arc::new(UnitMeta {
            max_width: Some("\"9".to_owned()),
            min_height: Some("1".to_owned()),
            ..UnitMeta::default()
        }));
        writer.write_unit(&unit);
        writer.write(&Event::EndGroup);
        let expected = concat!(
            "<group id=\"g\">\n",
            "<context-group name=\"rows\"><context context-type=\"x-a &lt;b&gt;&quot;\">",
            "1 &amp; 2&#x00a0;&gt;</context></context-group>\n",
            "<note>1 &amp; 2&#x00a0;&gt;</note>\n",
            "<trans-unit id=\"u\" maxwidth=\"&quot;9\" minheight=\"1\" size-unit=\"pixel\" ",
            "xml:space=\"preserve\">\n",
            "<source xml:lang=\"en\">c</source>\n</trans-unit>\n</group>\n",
        );
        assert_eq!(&writer.output[start..], expected);
    }

    #[test]
    fn codes_have_plain_line_ends() {
        assert_eq!(escaped("<a\r\nb\rc\n>", Escape::Code), "&lt;a\nb\nc\n>");
    }

    #[test]
    fn content_escapes_only_what_it_must() {
        assert_eq!(
            escaped("a<b>&\"'\t\n\r]]>", Escape::Content),
            "a&lt;b>&amp;\"'\t\n&#13;]]&gt;"
        );
    }

    #[test]
    fn attributes_also_escape_quotes_and_whitespace() {
        assert_eq!(escaped("\"\t\n'", Escape::Attribute), "&quot;&#9;&#10;'");
    }

    #[test]
    fn characters_xml_forbids_are_replaced() {
        assert_eq!(
            escaped("a\u{1}\u{FFFF}ｂ\u{FFFD}", Escape::Content),
            "a\u{FFFD}\u{FFFD}ｂ\u{FFFD}"
        );
    }
}
