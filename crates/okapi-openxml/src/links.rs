//! The addresses of links to places outside of a document, in the `.rels` files.

use okapi_core::{ResourceId, TextFragment, TextUnit};
use quick_xml::escape::unescape;

use crate::symbols::Namespace;
use crate::tokens::Tokens;
use crate::units::{PlacedUnit, UnitPlace};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

const EXTERNAL: &str = "External";

/// Whether any of the relationships goes to something outside of the document.
pub(crate) fn has_external(tokens: &Tokens<'_>) -> Result<bool> {
    for token in relationships(tokens) {
        let mode = tokens.attribute(token, Namespace::NONE, "TargetMode")?;
        if mode.as_deref() == Some(EXTERNAL) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn relationships(tokens: &Tokens<'_>) -> impl Iterator<Item = usize> {
    (0..tokens.len()).filter(|&token| tokens.starts(token, "Relationship"))
}

/// Calls `sink` with the addresses of links. `namespace` is that of the relationship types
/// in the document, and the identifiers start with `id`.
pub(crate) fn extract(
    tokens: &Tokens<'_>,
    namespace: &str,
    id: &str,
    sink: &mut dyn FnMut(PlacedUnit<'_>),
) -> Result<()> {
    let mut number = 0;
    for token in relationships(tokens) {
        let (mut is_link, mut is_external, mut target) = (false, false, None);
        for attribute in tokens.attributes(token) {
            let attribute = attribute?;
            if attribute.namespace != Namespace::NONE {
                continue;
            }
            match attribute.local {
                "Type" => {
                    let kind = attribute.value.strip_prefix(namespace);
                    is_link = kind == Some("/hyperlink");
                }
                "TargetMode" => is_external = attribute.value == EXTERNAL,
                "Target" => target = Some(attribute),
                _ => {}
            }
        }
        let target = target.filter(|target| is_link && is_external && !target.value.is_empty());
        let Some(target) = target else {
            continue;
        };
        number += 1;
        let id = ResourceId::named(format!("{id}-tu{number}"));
        let text = TextFragment::plain(escape(&target.value));
        sink(PlacedUnit {
            unit: TextUnit {
                preserve_whitespace: false,
                ..TextUnit::new(id, text, tokens.span(token))
            },
            place: UnitPlace::Escaped(target.span),
            depth: 0,
        });
    }
    Ok(())
}

/// Okapi takes the address as it would write it, with its escapes.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\r' => escaped.push_str("&#13;"),
            '\u{a0}' => escaped.push_str("&#x00a0;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// The address that a translation means. Someone may have written it without escapes.
pub(crate) fn address(text: &str) -> String {
    let mut address = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        address.push_str(&rest[..start]);
        rest = &rest[start..];
        // An escape ends before the next one starts.
        let end = rest[1..].find(['&', ';']).map_or(rest.len(), |end| end + 1);
        let end = end + usize::from(rest[end..].starts_with(';'));
        match unescape(&rest[..end]) {
            Ok(character) => {
                address.push_str(&character);
                rest = &rest[end..];
            }
            Err(_) => {
                address.push('&');
                rest = &rest[1..];
            }
        }
    }
    address.push_str(rest);
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_can_have_escapes_or_not() {
        let link = "https://example.com/?a='1'&b=\u{a0}";
        assert_eq!(
            escape(link),
            "https://example.com/?a=&apos;1&apos;&amp;b=&#x00a0;"
        );
        assert_eq!(address(&escape(link)), link);
        assert_eq!(address(link), link);
        assert_eq!(
            address("?a=1&b=2&amp;c&&#33;;&nbsp;&"),
            "?a=1&b=2&c&!;&nbsp;&"
        );
        // An escape cannot have another one in it.
        assert_eq!(address("&a&#33;&#33&amp;#33;"), "&a!&#33&#33;");
    }
}
