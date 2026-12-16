//! The `cfg` conditions the facts helper records for the code each
//! reference and module declaration is in; identity resolution evaluates
//! them for the measured target (`semantic::cfg`).
use serde::{Deserialize, Serialize};
use std::fmt;

/// A `cfg` predicate, as the facts helper read it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Cfg {
    /// `name`: an option that is set.
    Is(String),
    /// `name = "value"`.
    Equals(String, String),
    Not(Box<Cfg>),
    All(Vec<Cfg>),
    Any(Vec<Cfg>),
    /// A predicate the helper could not read, as written.
    Unparsed(String),
}

impl fmt::Display for Cfg {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |formatter: &mut fmt::Formatter<'_>, name: &str, items: &[Cfg]| {
            let items = items.iter().map(ToString::to_string).collect::<Vec<_>>();
            write!(formatter, "{name}({})", items.join(", "))
        };
        match self {
            Self::Is(name) => write!(formatter, "{name}"),
            Self::Equals(name, value) => write!(formatter, "{name} = {value:?}"),
            Self::Not(inner) => write!(formatter, "not({inner})"),
            Self::All(items) => list(formatter, "all", items),
            Self::Any(items) => list(formatter, "any", items),
            Self::Unparsed(text) => write!(formatter, "{text}"),
        }
    }
}
