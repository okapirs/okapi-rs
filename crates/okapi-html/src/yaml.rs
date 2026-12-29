//! Loads YAML the way Okapi does: a key that occurs twice has its last value.

use std::collections::HashMap;

use yaml_rust2::Yaml;
use yaml_rust2::parser::{Event, EventReceiver, Parser};
use yaml_rust2::scanner::TScalarStyle;
use yaml_rust2::yaml::Hash;

/// How much may be copied for anchors and aliases, in values and bytes of text.
/// Without a limit, a few lines could stand for more than fits into memory.
const MAX_COPIED: usize = 1_000_000;

pub fn load(text: &str) -> Result<Yaml, String> {
    let mut loader = Loader::default();
    let mut parser = Parser::new(text.chars());
    parser
        .load(&mut loader, false)
        .map_err(|error| error.to_string())?;
    if loader.copied > MAX_COPIED {
        return Err("aliases repeat too much".to_owned());
    }
    Ok(loader.document.unwrap_or(Yaml::Null))
}

#[derive(Default)]
struct Loader {
    open: Vec<Open>,
    anchors: HashMap<usize, Measured>,
    copied: usize,
    document: Option<Yaml>,
}

/// A list or map that has not ended.
struct Open {
    node: Node,
    anchor: usize,
    /// The size of what it holds so far.
    size: usize,
}

/// A value and how much it takes to copy it.
struct Measured {
    value: Yaml,
    size: usize,
}

enum Node {
    List(Vec<Yaml>),
    /// A map and the key that waits for its value.
    Map(Hash, Option<Yaml>),
}

impl EventReceiver for Loader {
    fn on_event(&mut self, event: Event) {
        let mut open = |node, anchor| {
            self.open.push(Open {
                node,
                anchor,
                size: 1,
            });
        };
        match event {
            Event::SequenceStart(anchor, _) => open(Node::List(Vec::new()), anchor),
            Event::MappingStart(anchor, _) => open(Node::Map(Hash::new(), None), anchor),
            Event::SequenceEnd | Event::MappingEnd => {
                let Some(Open { node, anchor, size }) = self.open.pop() else {
                    return;
                };
                let value = match node {
                    Node::List(items) => Yaml::Array(items),
                    Node::Map(map, _) => Yaml::Hash(map),
                };
                self.add(Measured { value, size }, anchor);
            }
            Event::Scalar(text, style, anchor, tag) => {
                let size = 1 + text.len();
                let value = match (style, tag) {
                    (TScalarStyle::Plain, None) => Yaml::from_str(&text),
                    _ => Yaml::String(text),
                };
                self.add(Measured { value, size }, anchor);
            }
            Event::Alias(anchor) => {
                let node = match self.anchors.get(&anchor) {
                    Some(node) => copy(node, &mut self.copied),
                    None => None,
                };
                let missing = Measured {
                    value: Yaml::BadValue,
                    size: 1,
                };
                self.add(node.unwrap_or(missing), 0);
            }
            _ => {}
        }
    }
}

/// Copies a value unless too much has been copied already.
fn copy(node: &Measured, copied: &mut usize) -> Option<Measured> {
    *copied += node.size;
    (*copied <= MAX_COPIED).then(|| Measured {
        value: node.value.clone(),
        size: node.size,
    })
}

impl Loader {
    fn add(&mut self, node: Measured, anchor: usize) {
        if anchor > 0
            && let Some(copy) = copy(&node, &mut self.copied)
        {
            self.anchors.insert(anchor, copy);
        }
        let Some(open) = self.open.last_mut() else {
            self.document = Some(node.value);
            return;
        };
        open.size += node.size;
        match &mut open.node {
            Node::List(items) => items.push(node.value),
            Node::Map(map, key) => match key.take() {
                None => *key = Some(node.value),
                Some(key) => match map.get_mut(&key) {
                    Some(value) => *value = node.value,
                    None => {
                        map.insert(key, node.value);
                    }
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_value_of_a_key_counts() {
        let yaml = load("a: 1\nb: {c: [x, 'no', true], d}\na: 2").unwrap();
        assert_eq!(yaml["a"].as_i64(), Some(2));
        let expected = [
            Yaml::String("x".into()),
            Yaml::String("no".into()),
            Yaml::Boolean(true),
        ];
        assert_eq!(yaml["b"]["c"].as_vec().unwrap(), &expected);
        assert!(yaml["b"]["d"].is_null());
    }

    #[test]
    fn aliases_cannot_fill_the_memory() {
        let mut text = "a0: &a0 [x, x]\n".to_owned();
        for i in 1..40 {
            text += &format!("a{i}: &a{i} [*a{0}, *a{0}]\n", i - 1);
        }
        assert!(load(&text).is_err());
        let text = format!("a: &a {}\nb: [{}]", "x".repeat(2000), "*a,".repeat(1000));
        assert!(load(&text).is_err());
        // Quadratic time would be minutes.
        let text = format!(
            "a: &a [{0}]\nb: [{1}]",
            "1,".repeat(100_000),
            "*a,".repeat(100_000)
        );
        assert!(load(&text).is_err());
    }

    #[test]
    fn anchors() {
        let yaml = load("a: &x [1]\nb: *x").unwrap();
        assert_eq!(yaml["a"], yaml["b"]);
    }
}
