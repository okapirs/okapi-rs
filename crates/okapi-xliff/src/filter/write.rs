//! Writes the units of an XLIFF document to another one.

use std::borrow::Cow;
use std::fmt::Write;

use okapi_core::{CodeKind, language_tag};

use super::document::{About, ContextGroup, File, Group, Note, Sizes, Unit};
use super::text::{Container, Fragment};
use crate::writer::{Escape, attribute, context_type, escape, resource_type};

/// The languages of the new document.
#[derive(Clone, Copy)]
pub(super) struct Languages<'l> {
    pub source: &'l str,
    pub target: Option<&'l str>,
    /// The language of targets that do not name it.
    pub own_target: &'l str,
}

/// The name of a file as Okapi's command line writes it.
pub(super) fn file_name<'f>(file: &'f File<'_>) -> Cow<'f, str> {
    match file.original.contains('\\') {
        true => file.original.replace('\\', "/").into(),
        false => file.original.as_ref().into(),
    }
}

pub(super) fn start_group(output: &mut String, group: &Group<'_>) {
    output.push_str("<group");
    attribute(output, "id", &group.id);
    optional(
        output,
        "resname",
        group.name.as_deref().filter(|name| !name.is_empty()),
    );
    if let Some(group_type) = group.group_type.as_deref().filter(|own| !own.is_empty()) {
        resource_type(output, group_type);
    }
    sizes(output, &group.sizes);
    output.push_str(">\n");
    if let Some(context) = &group.context {
        context_group(output, context);
    }
}

pub(super) fn unit(output: &mut String, unit: &mut Unit<'_>, languages: Languages<'_>) {
    output.push_str("<trans-unit");
    attribute(output, "id", &unit.id);
    optional(
        output,
        "resname",
        unit.name.as_deref().filter(|name| !name.is_empty()),
    );
    sizes(output, &unit.sizes);
    if let Some(unit_type) = unit.unit_type.as_deref().filter(|own| !own.is_empty()) {
        resource_type(output, unit_type);
    }
    if !unit.is_translatable {
        output.push_str(" translate=\"no\"");
    }
    if unit.is_approved && unit.target.is_some() {
        output.push_str(" approved=\"yes\"");
    }
    if unit.preserve_whitespace {
        output.push_str(" xml:space=\"preserve\"");
    }
    output.push_str(">\n");

    output.push_str("<source");
    attribute(output, "xml:lang", languages.source);
    optional(output, "coord", unit.coordinates.as_deref());
    output.push('>');
    unit.source.balance();
    container(output, &unit.source, false);
    output.push_str("</source>\n");
    if unit.source.is_segmented {
        output.push_str("<seg-source>");
        container(output, &unit.source, true);
        output.push_str("</seg-source>\n");
    }
    if let Some(language) = languages.target {
        output.push_str("<target");
        attribute(output, "xml:lang", language);
        match unit
            .target
            .as_mut()
            .filter(|target| !target.content.is_empty())
        {
            Some(target) => {
                optional(output, "state", target.state.as_deref());
                optional(output, "state-qualifier", target.state_qualifier.as_deref());
                optional(output, "coord", target.coordinates.as_deref());
                output.push('>');
                target.content.balance();
                container(output, &target.content, true);
            }
            None => {
                optional(output, "coord", unit.coordinates.as_deref());
                output.push('>');
                container(output, &unit.source, true);
            }
        }
        output.push_str("</target>\n");
        alternatives(output, unit, languages);
    }
    if let Some(context) = &unit.context {
        context_group(output, context);
    }
    for note in &unit.notes {
        self::note(output, note);
    }
    output.push_str("</trans-unit>\n");
}

fn alternatives(output: &mut String, unit: &mut Unit<'_>, languages: Languages<'_>) {
    for alternative in &mut unit.alternatives {
        let Some((language, target)) = &mut alternative.target else {
            continue;
        };
        output.push_str("<alt-trans");
        optional(output, "mid", alternative.segment.as_deref());
        if alternative.score > 0 {
            attribute(output, "match-quality", &alternative.score.to_string());
        }
        attribute(output, "origin", &alternative.origin);
        optional(output, "okp:matchType", alternative.match_type.as_deref());
        optional(output, "okp:engine", alternative.engine.as_deref());
        output.push('>');
        let tag = |language: &Option<Cow<'_, str>>, default: &str| match language {
            Some(language) => language_tag(language),
            None => default.to_owned(),
        };
        if let Some((language, source)) = &mut alternative.source
            && !source.is_empty()
        {
            output.push_str("<source");
            attribute(output, "xml:lang", &tag(language, languages.source));
            output.push('>');
            fragment(output, &source.joined());
            output.push_str("</source>\n");
        }
        output.push_str("<target");
        attribute(output, "xml:lang", &tag(language, languages.own_target));
        output.push('>');
        fragment(output, &target.joined());
        output.push_str("</target>\n");
        if let Some(context) = &alternative.context {
            context_group(output, context);
        }
        output.push_str("</alt-trans>\n");
    }
}

fn container(output: &mut String, content: &Container<'_>, with_segments: bool) {
    for part in &content.parts {
        let id = part.id.as_deref();
        let id = id.filter(|_| with_segments && content.is_segmented);
        if let Some(id) = id {
            output.push_str("<mrk");
            attribute(output, "mid", id);
            output.push_str(" mtype=\"seg\">");
        }
        fragment(output, &part.fragment);
        if id.is_some() {
            output.push_str("</mrk>");
        }
    }
}

fn fragment(output: &mut String, fragment: &Fragment<'_>) {
    let mut copied = 0;
    for code in &fragment.codes {
        escape(output, &fragment.text[copied..code.offset], Escape::Content);
        copied = code.offset;
        if let Some(mark) = code.written_mark() {
            match code.kind {
                CodeKind::Close => output.push_str("</mrk>"),
                _ => {
                    let _ = write!(output, "<{mark}>");
                }
            }
            continue;
        }
        let (element, position) = match (code.kind, code.is_paired) {
            (CodeKind::Placeholder, _) => ("ph", ""),
            (CodeKind::Open, true) => ("bpt", ""),
            (CodeKind::Close, true) => ("ept", ""),
            (CodeKind::Open, false) => ("it", " pos=\"open\""),
            (CodeKind::Close, false) => ("it", " pos=\"close\""),
        };
        output.push('<');
        output.push_str(element);
        match &code.original_id {
            Some(id) => attribute(output, "id", id),
            None => {
                let _ = write!(output, " id=\"{}\"", code.id);
            }
        }
        output.push_str(position);
        output.push('>');
        escape(output, &code.data, Escape::Code);
        let _ = write!(output, "</{element}>");
    }
    escape(output, &fragment.text[copied..], Escape::Content);
}

fn note(output: &mut String, note: &Note<'_>) {
    output.push_str("<note");
    let about = note.about.map(|about| match about {
        About::General => "general",
        About::Source => "source",
        About::Target => "target",
    });
    optional(output, "annotates", about);
    optional(output, "from", note.from.as_deref());
    if let Some(priority) = note.priority {
        attribute(output, "priority", &priority.to_string());
    }
    output.push('>');
    escape(output, &note.text, Escape::Content);
    output.push_str("</note>\n");
}

fn context_group(output: &mut String, group: &ContextGroup<'_>) {
    output.push_str("<context-group");
    optional(output, "name", group.name.as_deref());
    optional(output, "purpose", group.purpose.as_deref());
    optional(output, "crc", group.crc.as_deref());
    output.push('>');
    for context in &group.contexts {
        escape(output, &context.before, Escape::Content);
        output.push_str("<context");
        attribute(output, "context-type", &context_type(&context.context_type));
        optional(
            output,
            "match-mandatory",
            context.match_mandatory.as_deref(),
        );
        optional(output, "crc", context.crc.as_deref());
        output.push('>');
        escape(output, &context.value, Escape::Content);
        output.push_str("</context>");
    }
    escape(output, &group.end, Escape::Content);
    output.push_str("</context-group>\n");
}

fn sizes(output: &mut String, sizes: &Sizes<'_>) {
    optional(output, "maxwidth", sizes.width.as_deref());
    optional(output, "maxheight", sizes.height.as_deref());
    if sizes.width.is_some() || sizes.height.is_some() {
        attribute(
            output,
            "size-unit",
            sizes.unit.as_deref().unwrap_or("pixel"),
        );
    }
}

pub(super) fn optional(output: &mut String, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        attribute(output, name, value);
    }
}
