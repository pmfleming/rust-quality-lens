//! `[limits]`: the project's values for the limits it overrides. Its keys
//! are project-code limits; `[limits.inline_tests]` and
//! `[limits.external_tests]` take the same keys for those classes, and
//! `[[limits.shared_modules]]` names modules shared on purpose.
use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::shared::{self, SharedModule};
use super::{Limit, STANDARD, Strength, find};
use crate::facts::CodeClass;

/// The values a project set, per class of code, and its shared modules.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Config {
    values: [BTreeMap<String, f64>; 3],
    shared: Vec<SharedModule>,
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut table = BTreeMap::<String, toml::Value>::deserialize(deserializer)?;
        let shared = table.remove(shared::KEY).map(shared::parse).transpose();
        let shared = shared.map_err(serde::de::Error::custom)?;
        let config = Self::from_entries(table.iter(), true).map_err(serde::de::Error::custom)?;
        Ok(Self {
            shared: shared.unwrap_or_default(),
            ..config
        })
    }
}

/// How a key is written in `rqlens.toml`.
fn key(class: CodeClass, id: &str) -> String {
    match class {
        CodeClass::Project => format!("limits.{id}"),
        class => format!("limits.{}.{id}", class.as_str()),
    }
}

impl Config {
    /// The values of a `[limits]` table. `strict` rejects tables that name no
    /// test class and values that are not numbers; otherwise they, and
    /// limits this binary does not know, are skipped: an earlier rqlens may
    /// have had other limits. Shared modules are not read here: they are not
    /// compared with the previous commit, and an earlier rqlens skips them
    /// as a value that is not a number.
    pub(super) fn from_entries<'a>(
        entries: impl Iterator<Item = (&'a String, &'a toml::Value)>,
        strict: bool,
    ) -> Result<Self, String> {
        let mut config = Self::default();
        for (name, value) in entries {
            let Some(table) = value.as_table() else {
                config.insert(CodeClass::Project, name, value, strict)?;
                continue;
            };
            match CodeClass::parse(name).filter(|class| *class != CodeClass::Project) {
                Some(class) => {
                    for (id, value) in table {
                        config.insert(class, id, value, strict)?;
                    }
                }
                None if strict => {
                    return Err(format!(
                        "unknown table limits.{name}; expected limits.inline_tests or limits.external_tests"
                    ));
                }
                None => {}
            }
        }
        Ok(config)
    }

    fn insert(
        &mut self,
        class: CodeClass,
        id: &str,
        value: &toml::Value,
        strict: bool,
    ) -> Result<(), String> {
        let number = value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64));
        match number {
            Some(number) if strict || find(id).is_some() => {
                self.values[class as usize].insert(id.to_string(), number);
                Ok(())
            }
            None if strict => Err(format!("{} must be a number", key(class, id))),
            _ => Ok(()),
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for class in CodeClass::ALL {
            for (id, value) in &self.values[class as usize] {
                let Some(limit) = find(id) else {
                    let known = STANDARD.iter().map(|limit| limit.id).collect::<Vec<_>>();
                    bail!(
                        "unknown limit {}; expected one of {}",
                        key(class, id),
                        known.join(", ")
                    );
                };
                if !value.is_finite()
                    || *value < 0.0
                    || limit.ceiling.is_some_and(|ceiling| *value > ceiling)
                {
                    bail!(
                        "{} must be a number from 0 to {}",
                        key(class, id),
                        limit.ceiling.unwrap_or(f64::MAX)
                    );
                }
            }
        }
        shared::validate(&self.shared)
    }

    /// `[[limits.shared_modules]]`, in the order written.
    pub(crate) fn shared_modules(&self) -> &[SharedModule] {
        &self.shared
    }

    /// The project's value of limit `id` for `class`, if it set one.
    pub(crate) fn configured(&self, class: CodeClass, id: &str) -> Option<f64> {
        self.values[class as usize].get(id).copied()
    }

    /// The value that applies to `limit` for `class`: the project's, or the
    /// class's standard; `None` when the class never fails a gate on it.
    pub(crate) fn effective(&self, class: CodeClass, limit: &Limit) -> Option<f64> {
        self.configured(class, limit.id)
            .or_else(|| limit.standard_for(class))
    }

    #[cfg(test)]
    pub(super) fn of(entries: &[(CodeClass, &str, f64)]) -> Self {
        let mut config = Self::default();
        for (class, id, value) in entries {
            config.values[*class as usize].insert((*id).to_string(), *value);
        }
        config
    }

    #[cfg(test)]
    pub(super) fn sharing(self, modules: &[(&str, &str)]) -> Self {
        let shared = modules.iter().map(|(module, reason)| SharedModule {
            module: (*module).into(),
            reason: (*reason).into(),
        });
        Self {
            shared: shared.collect(),
            ..self
        }
    }
}

/// The schema of one class's limits.
fn class_schema(class: CodeClass) -> serde_json::Map<String, Value> {
    STANDARD
        .iter()
        .map(|limit| {
            let standard = limit.standard_for(class);
            let description = match (class, limit.strength, standard) {
                (CodeClass::Project, strength, _) => format!(
                    "{} {} limit, {} the value. Setting it looser than the default warns.",
                    limit.description,
                    match strength {
                        Strength::Strong => "Strong",
                        Strength::Soft => "Soft",
                    },
                    limit.bound.words()
                ),
                (_, Strength::Soft, _) => format!(
                    "{} Soft limit for {}, {} the value.",
                    limit.description,
                    class.label(),
                    limit.bound.words()
                ),
                (_, Strength::Strong, standard) => format!(
                    "{} Where {} fail a gate, {} the value; beyond the project-code standard {} they warn. {}",
                    limit.description,
                    class.label(),
                    limit.bound.words(),
                    limit.standard,
                    match standard {
                        Some(_) => "Setting it looser than the default warns.",
                        None => "By default they never fail a gate on it.",
                    }
                ),
            };
            let mut schema = json!({"type": "number", "minimum": 0, "description": description});
            if let Some(standard) = standard {
                schema["default"] = json!(standard);
            }
            if let Some(ceiling) = limit.ceiling {
                schema["maximum"] = json!(ceiling);
            }
            (limit.id.to_string(), schema)
        })
        .collect()
}

pub(crate) fn config_schema() -> Value {
    let mut properties = class_schema(CodeClass::Project);
    for class in [CodeClass::InlineTests, CodeClass::ExternalTests] {
        let schema = json!({
            "type": "object", "additionalProperties": false, "properties": class_schema(class),
            "description": format!("Limits for {}, judged separately from project code.", class.label()),
        });
        properties.insert(class.as_str().to_string(), schema);
    }
    properties.insert(shared::KEY.into(), shared::schema());
    json!({
        "type": "object", "additionalProperties": false, "properties": properties,
        "description": "Overrides of the rqlens standard metric limits; the top-level keys are project code's. Projects should tighten them over time; a limit looser than its class's standard or than in the config's previous commit is reported as softened, and every shared module named warns."
    })
}

/// A limit the project set looser than its class's standard or than before.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Softening {
    pub(crate) limit: &'static str,
    pub(crate) class: CodeClass,
    /// The value that applies; `None` when the class never fails a gate.
    pub(crate) value: Option<f64>,
    pub(crate) standard: Option<f64>,
    /// The limit's value in the config's previous commit, when known.
    pub(crate) previous: Option<f64>,
    /// `standard` and/or `previous-commit`.
    pub(crate) softer_than: Vec<&'static str>,
}

/// Whether `value` is looser than `than`; a class that never fails a gate
/// (`None`) is the loosest.
fn looser(limit: &Limit, value: Option<f64>, than: Option<f64>) -> bool {
    match (value, than) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(value), Some(than)) => limit.bound.breached(value, than),
    }
}

/// Every limit and class set looser than its standard, or than in
/// `previous`.
pub(super) fn softenings(config: &Config, previous: Option<&Config>) -> Vec<Softening> {
    STANDARD
        .iter()
        .flat_map(|limit| CodeClass::ALL.map(|class| (limit, class)))
        .filter_map(|(limit, class)| {
            let value = config.effective(class, limit);
            let standard = limit.standard_for(class);
            let previous = previous.map(|previous| previous.effective(class, limit));
            let mut softer_than = Vec::new();
            if looser(limit, value, standard) {
                softer_than.push("standard");
            }
            if previous.is_some_and(|previous| looser(limit, value, previous)) {
                softer_than.push("previous-commit");
            }
            (!softer_than.is_empty()).then_some(Softening {
                limit: limit.id,
                class,
                value,
                standard,
                previous: previous.flatten(),
                softer_than,
            })
        })
        .collect()
}
