//! Typed access to environment variables.
//!
//! Every service reads its configuration through [`Env`] so that parsing rules
//! are the same everywhere and configuration code can be tested without
//! touching the process environment.

use std::collections::HashMap;
use std::fmt::Display;
use std::str::FromStr;

use crate::errors::{Result, VoipError};

/// Source of configuration variables.
#[derive(Debug, Clone)]
pub struct Env {
    vars: HashMap<String, String>,
}

impl Env {
    /// Snapshot of the process environment.
    pub fn process() -> Self {
        Self {
            vars: std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
        }
    }

    /// Build from explicit pairs.
    pub fn from_pairs<K, V>(pairs: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    /// Value of `name`, trimmed. An empty value counts as unset.
    pub fn get(&self, name: &str) -> Option<String> {
        self.vars
            .get(name)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    }

    /// Parse an optional variable. The value itself is never put in the error,
    /// because it may be a secret typed in the wrong place.
    pub fn parse<T>(&self, name: &str) -> Result<Option<T>>
    where
        T: FromStr,
        T::Err: Display,
    {
        self.get(name)
            .map(|raw| {
                raw.parse::<T>()
                    .map_err(|e| VoipError::Config(format!("{name} is invalid: {e}")))
            })
            .transpose()
    }

    /// Parse a variable, falling back to `default` when it is unset.
    pub fn parse_or<T>(&self, name: &str, default: T) -> Result<T>
    where
        T: FromStr,
        T::Err: Display,
    {
        Ok(self.parse(name)?.unwrap_or(default))
    }

    /// Comma-separated list, without empty items.
    pub fn list(&self, name: &str) -> Vec<String> {
        self.get(name)
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_values_count_as_unset() {
        let env = Env::from_pairs([("A", "  "), ("B", " x ")]);
        assert_eq!(env.get("A"), None);
        assert_eq!(env.get("B").as_deref(), Some("x"));
        assert_eq!(env.parse_or("A", 7_u16).unwrap(), 7);
    }

    #[test]
    fn parse_error_names_the_variable_but_not_its_value() {
        let env = Env::from_pairs([("PORT", "s3cret")]);
        let error = env.parse::<u16>("PORT").unwrap_err().to_string();
        assert!(error.contains("PORT"));
        assert!(!error.contains("s3cret"));
    }

    #[test]
    fn lists_are_split_on_commas() {
        let env = Env::from_pairs([("L", "a, b,,c ")]);
        assert_eq!(env.list("L"), ["a", "b", "c"]);
        assert!(env.list("MISSING").is_empty());
    }
}
