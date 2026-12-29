use std::collections::{BTreeMap, HashMap};

/// A filter configuration in Okapi's `.fprm` format.
///
/// Each line is `key=value`; a `.b` or `.i` suffix on the key marks a boolean or
/// an integer. Lines starting with `#` are comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Params {
    values: HashMap<String, String>,
}

impl Params {
    pub fn parse(data: &str) -> Self {
        let mut values = HashMap::new();
        for line in data.lines() {
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let (key, value) = match key.strip_suffix(".b").or_else(|| key.strip_suffix(".i")) {
                Some(key) => (key, value.trim().to_owned()),
                // Spaces matter in strings, so they are kept.
                None => (key, value.replace("$0d$", "\r").replace("$0a$", "\n")),
            };
            values.insert(key.to_owned(), value);
        }
        Self { values }
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn boolean(&self, key: &str) -> Option<bool> {
        self.string(key).map(|value| value == "true")
    }

    pub fn integer(&self, key: &str) -> Option<usize> {
        self.string(key)?.parse().ok()
    }

    /// The groups of keys that belong to the items of a list. Its length is under the key
    /// `name.number`, and the values of the first item under `name.0.` with their own keys. An
    /// item without any is skipped.
    pub fn groups(&self, name: &str) -> Vec<Self> {
        let count = self.integer(&format!("{name}.number")).unwrap_or(0);
        let mut groups: BTreeMap<usize, Self> = BTreeMap::new();
        for (key, value) in &self.values {
            let key = key
                .strip_prefix(name)
                .and_then(|key| key.strip_prefix('.')?.split_once('.'));
            let Some((digits, key)) = key else {
                continue;
            };
            let number = digits
                .parse::<usize>()
                .ok()
                .filter(|number| *number < count);
            if let Some(number) = number.filter(|number| number.to_string() == digits) {
                let group = groups.entry(number).or_default();
                group.values.insert(key.to_owned(), value.clone());
            }
        }
        groups.into_values().collect()
    }

    /// The strings of a list, which has its length under the key `count` and its items under
    /// `item` with their numbers. Like in Okapi, missing and empty items are skipped.
    pub fn list(&self, count: &str, item: &str) -> Vec<String> {
        let count = self.integer(count).unwrap_or(0);
        // The length can be any number, so the items are looked for among the keys.
        let items = self.values.iter().filter_map(|(key, value)| {
            let digits = key.strip_prefix(item)?;
            let number: usize = digits.parse().ok()?;
            let is_item = number < count && number.to_string() == digits && !value.is_empty();
            is_item.then_some((number, value))
        });
        let mut items: Vec<_> = items.collect();
        items.sort_unstable();
        items.into_iter().map(|(_, value)| value.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_typed_values_and_ignores_comments() {
        let params = Params::parse("#v1\r\na.b=true\r\n\r\nn.i=3\n# x=1\nrule=a=b $0a$");
        assert_eq!(params.boolean("a"), Some(true));
        assert_eq!(params.integer("n"), Some(3));
        assert_eq!(params.string("rule"), Some("a=b \n"));
        assert_eq!(params.string("x"), None);
    }

    #[test]
    fn groups_have_keys_of_their_own() {
        let data =
            "l.number.i=11\nl.10.a=x\nl.0.a=y\nl.0.b.c.b=true\nl.01.a=z\nl.11.a=z\nl.a=z\nll.1.a=z";
        let groups = Params::parse(data).groups("l");
        assert_eq!(
            groups,
            [Params::parse("a=y\nb.c=true"), Params::parse("a=x")]
        );
        assert!(Params::parse("l.0.a=y").groups("l").is_empty());
    }

    #[test]
    fn a_list_can_have_gaps() {
        let items = "a10=ten\na0=zero\na2=two\na1=\na02=other\na+3=other\na11=after\nab=no";
        let list = |count: &str| Params::parse(&format!("n.i={count}\n{items}")).list("n", "a");
        assert_eq!(list("11"), ["zero", "two", "ten"]);
        assert_eq!(list("2"), ["zero"]);
        assert_eq!(list("4000000000"), ["zero", "two", "ten", "after"]);
        assert!(Params::parse(items).list("n", "a").is_empty());
    }
}
