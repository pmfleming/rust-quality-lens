//! Column layout derived from a row struct's own `Deserialize` impl, and the
//! encoding of rows to and from typed SQL values.
//!
//! Tracing asks serde which fields a struct has and what type each field
//! requests. Rows therefore stay ordinary `#[derive(Serialize, Deserialize)]`
//! structs: the field list is written once and no item macro hides them from
//! source analysis. A row may embed one level of struct, such as a shared
//! identity: its fields become columns in place, so the table stays flat.
use anyhow::{Context, Result, bail};
use serde::de::{self, DeserializeOwned, DeserializeSeed, MapAccess, Visitor};
use serde::{Deserializer, Serialize};
use std::any::TypeId;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use turso::Value;

/// Storage class of a column. Booleans are integers constrained to 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Integer,
    Real,
    Bool,
}

/// One column of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ColumnSpec {
    pub(crate) name: &'static str,
    pub(crate) kind: Kind,
    pub(crate) nullable: bool,
    /// The row field of the embedded struct that holds this column, if any.
    pub(crate) group: Option<&'static str>,
}

impl ColumnSpec {
    /// This column's value in a row's serde form.
    fn value<'a>(&self, row: &'a serde_json::Value) -> &'a serde_json::Value {
        &self.group.map_or(row, |group| &row[group])[self.name]
    }
}

/// One column's definition: its storage class, nullability and, for booleans,
/// the 0-or-1 check.
pub(crate) fn column_ddl(column: &ColumnSpec) -> String {
    let (sql, check) = match column.kind {
        Kind::Text => ("TEXT", None),
        Kind::Integer => ("INTEGER", None),
        Kind::Real => ("REAL", None),
        Kind::Bool => (
            "INTEGER",
            Some(format!("CHECK(\"{0}\" IN (0, 1))", column.name)),
        ),
    };
    let null = if column.nullable { "" } else { " NOT NULL" };
    let check = check.map(|check| format!(" {check}")).unwrap_or_default();
    format!("\"{}\" {sql}{null}{check}", column.name)
}

/// Columns of `T`, traced once per type and cached for the process.
pub(crate) fn columns<T: DeserializeOwned + 'static>() -> Result<&'static [ColumnSpec]> {
    static CACHE: OnceLock<Mutex<HashMap<TypeId, &'static [ColumnSpec]>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(columns) = cache
        .lock()
        .ok()
        .and_then(|cache| cache.get(&TypeId::of::<T>()).copied())
    {
        return Ok(columns);
    }
    let mut tracer = Tracer::default();
    T::deserialize(&mut tracer).map_err(|error| anyhow::anyhow!("{error}"))?;
    let mut names = std::collections::HashSet::new();
    if let Some(column) = tracer
        .columns
        .iter()
        .find(|column| !names.insert(column.name))
    {
        bail!("column {} is declared twice", column.name);
    }
    let columns: &'static [ColumnSpec] = Box::leak(tracer.columns.into_boxed_slice());
    if let Ok(mut cache) = cache.lock() {
        cache.insert(TypeId::of::<T>(), columns);
    }
    Ok(columns)
}

/// SQL values of `row` in column order.
pub(crate) fn encode<T: Serialize>(row: &T, columns: &[ColumnSpec]) -> Result<Vec<Value>> {
    let object = serde_json::to_value(row)?;
    columns
        .iter()
        .map(|column| {
            Ok(match (column.kind, column.value(&object)) {
                (_, serde_json::Value::Null) => Value::Null,
                (Kind::Text, serde_json::Value::String(text)) => Value::Text(text.clone()),
                (Kind::Bool, serde_json::Value::Bool(flag)) => Value::Integer(i64::from(*flag)),
                (Kind::Integer, serde_json::Value::Number(number)) => Value::Integer(
                    number
                        .as_i64()
                        // Counts beyond i64::MAX saturate rather than wrap.
                        .or_else(|| number.as_u64().map(|_| i64::MAX))
                        .with_context(|| format!("{} is not an integer", column.name))?,
                ),
                (Kind::Real, serde_json::Value::Number(number)) => Value::Real(
                    number
                        .as_f64()
                        .with_context(|| format!("{} is not a number", column.name))?,
                ),
                (_, other) => bail!("{} cannot store {other}", column.name),
            })
        })
        .collect()
}

/// Rebuilds a row from SQL values in column order.
pub(crate) fn decode<T: DeserializeOwned>(values: Vec<Value>, columns: &[ColumnSpec]) -> Result<T> {
    let mut object = serde_json::Value::Object(serde_json::Map::new());
    for (column, value) in columns.iter().zip(values) {
        let field = match (column.kind, value) {
            (_, Value::Null) => serde_json::Value::Null,
            (Kind::Bool, Value::Integer(number)) => serde_json::Value::Bool(number != 0),
            (Kind::Real, Value::Integer(number)) => (number as f64).into(),
            (_, Value::Integer(number)) => number.into(),
            (_, Value::Real(number)) => number.into(),
            (_, Value::Text(text)) => text.into(),
            (_, Value::Blob(_)) => bail!("{} holds an unexpected BLOB", column.name),
        };
        let target = match column.group {
            Some(group) => &mut object[group],
            None => &mut object,
        };
        target[column.name] = field;
    }
    Ok(serde_json::from_value(object)?)
}

/// `row`'s serde form with embedded structs' fields in place, keyed as columns.
pub(crate) fn flat_json<T: Serialize>(row: &T) -> serde_json::Value {
    let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(row) else {
        return serde_json::Value::Null;
    };
    let mut flat = serde_json::Map::new();
    for (name, value) in fields {
        if let serde_json::Value::Object(embedded) = value {
            flat.extend(embedded);
        } else {
            flat.insert(name, value);
        }
    }
    serde_json::Value::Object(flat)
}

/// A deserializer that records the type each struct field asks for.
#[derive(Default)]
struct Tracer {
    columns: Vec<ColumnSpec>,
    field: Option<&'static str>,
    nullable: bool,
    in_struct: bool,
    group: Option<&'static str>,
}

type TraceResult<T> = std::result::Result<T, TraceError>;

#[derive(Debug)]
struct TraceError(String);

impl std::fmt::Display for TraceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for TraceError {}

impl de::Error for TraceError {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

impl Tracer {
    fn record(&mut self, kind: Kind) -> std::result::Result<(), TraceError> {
        let name = self
            .field
            .take()
            .ok_or_else(|| TraceError("table rows must be structs of scalar fields".into()))?;
        self.columns.push(ColumnSpec {
            name,
            kind,
            nullable: std::mem::take(&mut self.nullable),
            group: self.group,
        });
        Ok(())
    }

    fn unsupported(what: &str) -> TraceError {
        TraceError(format!(
            "table columns cannot be {what}; use text, integers, reals, booleans or options"
        ))
    }
}

impl<'de> Deserializer<'de> for &mut Tracer {
    type Error = TraceError;

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.nullable = true;
        visitor.visit_some(self)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Bool)?;
        visitor.visit_bool(false)
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_i64(0)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_i64(0)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_i64(0)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_i64(0)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_u64(0)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_u64(0)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_u64(0)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Integer)?;
        visitor.visit_u64(0)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Real)?;
        visitor.visit_f64(0.0)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Real)?;
        visitor.visit_f64(0.0)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Text)?;
        visitor.visit_char(' ')
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Text)?;
        visitor.visit_str("")
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> TraceResult<V::Value> {
        self.record(Kind::Text)?;
        visitor.visit_string(String::new())
    }

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("any"))
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("bytes"))
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("byte_buf"))
    }

    fn deserialize_unit<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("unit"))
    }

    fn deserialize_seq<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("seq"))
    }

    fn deserialize_map<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("map"))
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("identifier"))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("ignored_any"))
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> TraceResult<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> TraceResult<V::Value> {
        if std::mem::replace(&mut self.in_struct, true) {
            // A struct field embeds its fields as columns, one level deep.
            if self.group.is_some() || self.nullable {
                return Err(Tracer::unsupported("optional or nested embedded structs"));
            }
            self.group = self.field.take();
        }
        let value = visitor.visit_map(Fields {
            tracer: &mut *self,
            fields,
            index: 0,
        });
        self.group = None;
        value
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _visitor: V,
    ) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("unit structs"))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, _visitor: V) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("tuples"))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        _visitor: V,
    ) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("tuple structs"))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        _visitor: V,
    ) -> TraceResult<V::Value> {
        Err(Tracer::unsupported("enums"))
    }
}

/// Presents each declared field once, recording its type as it is read.
struct Fields<'a> {
    tracer: &'a mut Tracer,
    fields: &'static [&'static str],
    index: usize,
}

impl<'de> MapAccess<'de> for Fields<'_> {
    type Error = TraceError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, TraceError> {
        let Some(field) = self.fields.get(self.index) else {
            return Ok(None);
        };
        self.tracer.field = Some(field);
        seed.deserialize(de::value::BorrowedStrDeserializer::new(field))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> TraceResult<V::Value> {
        self.index += 1;
        seed.deserialize(&mut *self.tracer)
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, columns, decode, encode};
    use anyhow::Result;
    use serde::Deserialize;
    use serde::Serialize;
    use turso::Value;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Probe {
        name: String,
        count: usize,
        score: Option<f64>,
        flag: bool,
        line: Option<i64>,
        tiny: i8,
        small: i16,
        word: i32,
        byte: u8,
        short: u16,
        wide: u32,
        big: u64,
        ratio: f32,
        letter: char,
    }

    #[test]
    fn deserialize_tracing_yields_typed_nullable_columns_and_round_trips() -> Result<()> {
        let columns = columns::<Probe>()?;
        let kinds = columns
            .iter()
            .map(|column| (column.name, column.kind, column.nullable))
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                ("name", Kind::Text, false),
                ("count", Kind::Integer, false),
                ("score", Kind::Real, true),
                ("flag", Kind::Bool, false),
                ("line", Kind::Integer, true),
                ("tiny", Kind::Integer, false),
                ("small", Kind::Integer, false),
                ("word", Kind::Integer, false),
                ("byte", Kind::Integer, false),
                ("short", Kind::Integer, false),
                ("wide", Kind::Integer, false),
                ("big", Kind::Integer, false),
                ("ratio", Kind::Real, false),
                ("letter", Kind::Text, false),
            ]
        );
        let row = Probe {
            name: "x".into(),
            count: 3,
            score: None,
            flag: true,
            line: Some(7),
            tiny: -1,
            small: -2,
            word: -3,
            byte: 4,
            short: 5,
            wide: 6,
            big: 7,
            ratio: 0.5,
            letter: 'q',
        };
        let values = encode(&row, columns)?;
        assert_eq!(values[3], Value::Integer(1));
        assert_eq!(values[2], Value::Null);
        assert_eq!(decode::<Probe>(values, columns)?, row);
        Ok(())
    }

    /// A newtype is a column of the type it wraps; a field the store cannot
    /// type is refused, saying what it is, and never guessed.
    #[test]
    fn newtypes_unwrap_and_unsupported_field_types_are_refused() -> Result<()> {
        #[derive(Deserialize)]
        struct Id(String);
        #[derive(Deserialize)]
        struct Wrapped {
            id: Id,
        }
        let wrapped = columns::<Wrapped>()?;
        assert_eq!((wrapped[0].name, wrapped[0].kind), ("id", Kind::Text));
        let row = decode::<Wrapped>(vec![Value::Text("x".into())], wrapped)?;
        assert_eq!(row.id.0, "x");
        #[derive(Deserialize)]
        struct Marker;
        #[derive(Deserialize)]
        struct Point(u8, u8);
        let _fields_exist_to_be_refused = |point: Point| point.0 + point.1;
        #[derive(Deserialize)]
        enum Choice {
            A,
        }
        /// A row of one `T` field; why its columns cannot be traced.
        fn refusal<T: serde::de::DeserializeOwned + 'static>() -> String {
            #[derive(Deserialize)]
            struct Row<T> {
                _field: T,
            }
            let error = columns::<Row<T>>().err();
            error.map(|error| error.to_string()).unwrap_or_default()
        }
        for (kind, error) in [
            ("seq", refusal::<Vec<String>>()),
            ("tuples", refusal::<(u8, u8)>()),
            ("map", refusal::<std::collections::HashMap<String, u8>>()),
            ("unit", refusal::<()>()),
            ("any", refusal::<serde_json::Value>()),
            ("unit structs", refusal::<Marker>()),
            ("tuple structs", refusal::<Point>()),
            ("enums", refusal::<Choice>()),
        ] {
            assert!(
                error.contains(&format!("cannot be {kind};")),
                "{kind}: {error}"
            );
        }
        // A field type's own refusal is reported as it is.
        struct Refused;
        impl<'de> Deserialize<'de> for Refused {
            fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
                Err(serde::de::Error::custom("refused by the field type"))
            }
        }
        let custom = refusal::<Refused>();
        assert!(custom.contains("refused by the field type"), "{custom}");
        Ok(())
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Identity {
        key: String,
        line: Option<i64>,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Embedding {
        tool: String,
        identity: Identity,
    }

    #[test]
    fn an_embedded_struct_stores_its_fields_as_flat_columns_in_place() -> Result<()> {
        let columns = columns::<Embedding>()?;
        let layout = columns.iter().map(|column| (column.name, column.group));
        let identity = Some("identity");
        let expected = [("tool", None), ("key", identity), ("line", identity)];
        assert!(layout.eq(expected) && columns[2].nullable);
        let key = "k".to_string();
        let row = Embedding {
            tool: "t".into(),
            identity: Identity { key, line: None },
        };
        let flat = serde_json::json!({"tool": "t", "key": "k", "line": null});
        assert_eq!(super::flat_json(&row), flat);
        let values = encode(&row, columns)?;
        assert_eq!(values[1], Value::Text("k".into()));
        assert_eq!(decode::<Embedding>(values, columns)?, row);
        #[derive(Deserialize)]
        struct Twice {
            _outer: Embedding,
        }
        #[derive(Deserialize)]
        struct Clash {
            #[serde(rename = "key")]
            _key: String,
            _identity: Identity,
        }
        assert!(super::columns::<Twice>().is_err(), "one level only");
        assert!(super::columns::<Clash>().is_err(), "names stay unique");
        Ok(())
    }
}
