use std::fmt;

/// Parameters of a URI or of a header: `;name=value;flag`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Params(Vec<(String, Option<String>)>);

impl Params {
    /// Read `;a=b;c`. The leading semicolon is optional.
    pub fn parse(text: &str) -> Self {
        let entries = split_outside_quotes(text, ';')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| match entry.split_once('=') {
                Some((name, value)) => (name.trim().to_string(), Some(value.trim().to_string())),
                None => (entry.to_string(), None),
            });
        Self(entries.collect())
    }

    /// Value of `name`: `Some(None)` when it is present without a value.
    pub fn entry(&self, name: &str) -> Option<Option<&str>> {
        self.0
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_deref())
    }

    /// Value of `name`, if it has one.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.entry(name).flatten()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    /// Add or replace a parameter.
    pub fn set(&mut self, name: &str, value: Option<&str>) {
        let value = value.map(str::to_string);
        match self
            .0
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            Some(entry) => entry.1 = value,
            None => self.0.push((name.to_string(), value)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Params {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, value) in &self.0 {
            match value {
                Some(value) => write!(f, ";{name}={value}")?,
                None => write!(f, ";{name}")?,
            }
        }
        Ok(())
    }
}

/// Split `text` at each `separator` that is neither inside a quoted string nor
/// between angle brackets.
pub(super) fn split_outside_quotes(text: &str, separator: char) -> impl Iterator<Item = &str> {
    let (mut quoted, mut escaped, mut brackets) = (false, false, 0_u32);
    text.split(move |c: char| {
        if escaped {
            escaped = false;
            return false;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => brackets += 1,
            '>' if !quoted => brackets = brackets.saturating_sub(1),
            _ => return c == separator && !quoted && brackets == 0,
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters_keep_their_order_and_ignore_case() {
        let mut params = Params::parse(";Tag=abc;lr;x=\"a;b\"");
        assert_eq!(params.get("tag"), Some("abc"));
        assert_eq!(params.entry("LR"), Some(None));
        assert_eq!(params.get("x"), Some("\"a;b\""));
        params.set("tag", Some("def"));
        params.set("new", None);
        assert_eq!(params.to_string(), ";Tag=def;lr;x=\"a;b\";new");
    }

    #[test]
    fn separators_inside_quotes_and_brackets_do_not_count() {
        let text = r#""a, \" b" <sip:x,y@h>, <sip:z@h>"#;
        let parts: Vec<_> = split_outside_quotes(text, ',').map(str::trim).collect();
        assert_eq!(parts, [r#""a, \" b" <sip:x,y@h>"#, "<sip:z@h>"]);
    }
}
