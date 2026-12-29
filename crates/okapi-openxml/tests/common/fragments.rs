//! A short way to write texts with codes.

use okapi_core::{Code, CodeKind, TextFragment};

/// The text with its codes, such as `[1]bold[/1]` and `[2/]`.
pub fn show(fragment: &TextFragment<'_>) -> String {
    let mut shown = fragment.text.to_string();
    for code in fragment.codes.iter().rev() {
        let id = code.id;
        let tag = match code.kind {
            CodeKind::Open => format!("[{id}]"),
            CodeKind::Close => format!("[/{id}]"),
            CodeKind::Placeholder => format!("[{id}/]"),
        };
        shown.insert_str(code.offset, &tag);
    }
    shown
}

/// The opposite of [`show`], for a target of `source`.
pub fn fragment(shown: &str, source: &TextFragment<'_>) -> TextFragment<'static> {
    let mut target = TextFragment::default();
    let mut text = String::new();
    let mut rest = shown;
    while let Some((before, after)) = rest.split_once('[') {
        text.push_str(before);
        let (code, after) = after.split_once(']').unwrap();
        rest = after;
        let kind = match (code.strip_prefix('/'), code.strip_suffix('/')) {
            (Some(_), _) => CodeKind::Close,
            (_, Some(_)) => CodeKind::Placeholder,
            _ => CodeKind::Open,
        };
        let id: u32 = code.trim_matches('/').parse().unwrap();
        let same = |code: &&Code<'_>| code.id == id && code.kind == kind;
        let mut code = source.codes.iter().find(same).unwrap().clone().into_owned();
        code.offset = text.len();
        target.codes.push(code);
    }
    text.push_str(rest);
    target.text = text.into();
    target
}
