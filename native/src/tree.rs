//! Compact value tree for syntax nodes and the records built from them.
//!
//! It has the JSON data model and the indexing behavior of `serde_json::Value`, but is made for
//! large syntax trees: field names and node types are static strings, objects are small vectors in
//! insertion order, and strings, arrays and objects are shared. Cloning a subtree is therefore one
//! reference count, so the same method body can appear in several indexes without being copied.
//! Mutation copies only the level it changes, and only while that level is shared.
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{MapAccess, SeqAccess, Visitor},
};
use std::{
    borrow::Cow,
    collections::HashSet,
    ops::{Deref, Index, IndexMut},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Static(&'static str),
    String(Arc<str>),
    Array(List),
    Object(Map),
    /// The attributes every node has; most of a tree's objects are of this kind.
    Position(Arc<[Value; 4]>),
}

/// Field names of [`Value::Position`], in order.
const POSITION: [&str; 4] = ["startFilePos", "endFilePos", "startLine", "endLine"];

static NULL: Value = Value::Null;

/// A shared array; the empty array needs no allocation.
#[derive(Debug, Clone, Default)]
pub struct List(Option<Arc<Vec<Value>>>);

impl List {
    fn make_mut(&mut self) -> &mut Vec<Value> {
        Arc::make_mut(self.0.get_or_insert_default())
    }
}
impl Deref for List {
    type Target = [Value];
    fn deref(&self) -> &[Value] {
        self.0.as_ref().map_or(&[], |items| items.as_slice())
    }
}
impl PartialEq for List {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}
impl<'a> IntoIterator for &'a List {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A shared object with a handful of fields in insertion order.
#[derive(Debug, Clone, Default)]
pub struct Map(Arc<Vec<(&'static str, Value)>>);

impl Map {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        // `nodeType` and `attributes` are read most and come last.
        self.0
            .iter()
            .rev()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value)
    }
    pub fn insert(&mut self, key: &'static str, value: Value) {
        let fields = Arc::make_mut(&mut self.0);
        match fields.iter_mut().find(|(name, _)| *name == key) {
            Some((_, current)) => *current = value,
            None => fields.push((key, value)),
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.0.iter().map(|(key, value)| (*key, value))
    }
    /// Give back unused capacity of a finished object.
    pub fn shrink(&mut self) {
        Arc::make_mut(&mut self.0).shrink_to_fit();
    }
    fn entry_or_null(&mut self, key: &'static str) -> &mut Value {
        let fields = Arc::make_mut(&mut self.0);
        let position = fields
            .iter()
            .position(|(name, _)| *name == key)
            .unwrap_or_else(|| {
                fields.push((key, Value::Null));
                fields.len() - 1
            });
        &mut fields[position].1
    }
}
impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .iter()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}
impl FromIterator<(&'static str, Value)> for Map {
    fn from_iter<T: IntoIterator<Item = (&'static str, Value)>>(fields: T) -> Self {
        Self(Arc::new(fields.into_iter().collect()))
    }
}

/// Field names of decoded objects. Node records use a small fixed vocabulary, so each distinct
/// name is stored once for the process lifetime.
fn intern(key: &str) -> &'static str {
    static NAMES: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(name) = names.get(key) {
        return name;
    }
    let name: &'static str = Box::leak(key.into());
    names.insert(name);
    name
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
    pub fn is_string(&self) -> bool {
        self.as_str().is_some()
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Static(value) => Some(value),
            Self::String(value) => Some(value),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&Map> {
        match self {
            Self::Object(fields) => Some(fields),
            _ => None,
        }
    }
    /// The offsets (the end is inclusive) and lines of a node.
    pub fn position(start: usize, end: usize, start_line: usize, end_line: usize) -> Value {
        Self::Position(Arc::new(
            [start, end, start_line, end_line].map(Value::from),
        ))
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Object(fields) => fields.get(key),
            Self::Position(values) => {
                let index = POSITION.iter().position(|name| *name == key)?;
                Some(&values[index])
            }
            _ => None,
        }
    }
    pub fn take(&mut self) -> Value {
        std::mem::take(self)
    }
}

impl<'a> Index<&'a str> for Value {
    type Output = Value;
    fn index(&self, key: &'a str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}
impl IndexMut<&'static str> for Value {
    fn index_mut(&mut self, key: &'static str) -> &mut Value {
        if self.is_null() {
            *self = Self::Object(Map::new());
        } else if let Self::Position(values) = self {
            *self = Self::Object(POSITION.into_iter().zip(values.iter().cloned()).collect());
        }
        match self {
            Self::Object(fields) => fields.entry_or_null(key),
            _ => panic!("cannot access field {key} of a value that is not an object"),
        }
    }
}
impl Index<usize> for Value {
    type Output = Value;
    fn index(&self, index: usize) -> &Value {
        self.as_array()
            .and_then(|items| items.get(index))
            .unwrap_or(&NULL)
    }
}
impl IndexMut<usize> for Value {
    fn index_mut(&mut self, index: usize) -> &mut Value {
        match self {
            Self::Array(items) => &mut items.make_mut()[index],
            _ => panic!("cannot access item {index} of a value that is not an array"),
        }
    }
}

impl PartialEq<str> for Value {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == Some(other)
    }
}
impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == Some(*other)
    }
}
impl PartialEq<bool> for Value {
    fn eq(&self, other: &bool) -> bool {
        self.as_bool() == Some(*other)
    }
}
impl PartialEq<i64> for Value {
    fn eq(&self, other: &i64) -> bool {
        self.as_i64() == Some(*other)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<f64> for Value {
    fn from(value: f64) -> Self {
        // JSON has no representation for the others.
        if value.is_finite() {
            Self::Float(value)
        } else {
            Self::Null
        }
    }
}
macro_rules! from_integer {
    ($($integer:ty),*) => {$(
        impl From<$integer> for Value {
            fn from(value: $integer) -> Self {
                i64::try_from(value).map_or(Self::Float(value as f64), Self::Int)
            }
        }
    )*};
}
from_integer!(i32, i64, u8, u32, u64, usize);
impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}
impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value.into())
    }
}
impl From<Cow<'_, str>> for Value {
    fn from(value: Cow<'_, str>) -> Self {
        Self::String(Arc::from(&*value))
    }
}
impl From<Map> for Value {
    fn from(value: Map) -> Self {
        Self::Object(value)
    }
}
impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(values: Vec<T>) -> Self {
        values.into_iter().collect()
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}
impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        let values: Vec<Value> = values.into_iter().map(Into::into).collect();
        Self::Array(List((!values.is_empty()).then(|| Arc::new(values))))
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = serde_json::to_string(self).map_err(|_| std::fmt::Error)?;
        formatter.write_str(&text)
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Int(value) => serializer.serialize_i64(*value),
            Self::Float(value) => serializer.serialize_f64(*value),
            Self::Static(value) => serializer.serialize_str(value),
            Self::String(value) => serializer.serialize_str(value),
            Self::Array(items) => serializer.collect_seq(items),
            Self::Object(fields) => serializer.collect_map(fields.iter()),
            Self::Position(values) => serializer.collect_map(POSITION.iter().zip(values.iter())),
        }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Tree;
        impl<'de> Visitor<'de> for Tree {
            type Value = Value;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_str<E>(self, value: &str) -> Result<Value, E> {
                Ok(value.into())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
                let mut result = Vec::<Value>::new();
                while let Some(item) = items.next_element()? {
                    result.push(item);
                }
                Ok(result.into())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
                let mut result = Map::new();
                while let Some(key) = fields.next_key::<Cow<'de, str>>()? {
                    result.insert(intern(&key), fields.next_value()?);
                }
                Ok(result.into())
            }
        }
        deserializer.deserialize_any(Tree)
    }
}

/// Writes syntax nodes for the PHP side without the fields it restores itself: `null`, `false` and
/// empty lists are left out and positions become `"@":[start,end,startLine,endLine]`.
pub struct Compact<'a>(pub &'a Value);

impl Compact<'_> {
    fn is_implied(key: &str, value: &Value) -> bool {
        match value {
            Value::Null | Value::Bool(false) => true,
            // These are nullable in PHP-Parser, where an empty list differs from `null`.
            Value::Array(items) => items.is_empty() && !matches!(key, "stmts" | "conds" | "body"),
            _ => false,
        }
    }
}

impl Serialize for Compact<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(items) => serializer.collect_seq(items.iter().map(Compact)),
            Value::Object(fields) if fields.get("nodeType").is_some() => {
                serializer.collect_map(fields.iter().filter_map(|(key, value)| match value {
                    Value::Position(_) => Some(("@", Compact(value))),
                    _ if Self::is_implied(key, value) => None,
                    _ => Some((key, Compact(value))),
                }))
            }
            Value::Object(fields) => {
                serializer.collect_map(fields.iter().map(|(key, value)| (key, Compact(value))))
            }
            Value::Position(values) => serializer.collect_seq(values.iter()),
            value => value.serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip_matches_serde_json() {
        let source = r#"{"b":[1,-2,3.5,1e300,[],{}],"a":{"text":"\u00e4\n\"","yes":true,"no":false,"none":null},"big":18446744073709551615}"#;
        let tree: Value = serde_json::from_str(source).unwrap();
        let reference: serde_json::Value = serde_json::from_str(source).unwrap();
        let reference = serde_json::to_string(&reference)
            .unwrap()
            .replace("18446744073709551615", "1.8446744073709552e+19");
        assert_eq!(serde_json::to_string(&tree).unwrap(), reference);
    }

    #[test]
    fn missing_members_read_as_null_and_are_created_on_write() {
        let mut value = json_move!({"name":"first","items":[1,2]});
        assert!(value["missing"]["deeper"][3].is_null());
        assert!(value["items"][7].is_null());
        value["attributes"]["line"] = json_move!(4);
        value["name"] = json_move!("second");
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            r#"{"name":"second","items":[1,2],"attributes":{"line":4}}"#
        );
    }

    #[test]
    fn positions_behave_like_objects() {
        let mut attributes = Value::position(3, 9, 1, 2);
        assert_eq!(attributes["endFilePos"].as_i64(), Some(9));
        assert!(attributes["comments"].is_null());
        let text = r#"{"startFilePos":3,"endFilePos":9,"startLine":1,"endLine":2"#;
        assert_eq!(attributes.to_string(), format!("{text}}}"));
        attributes["kind"] = json_move!(1);
        assert_eq!(attributes.to_string(), format!("{text},\"kind\":1}}"));
    }

    #[test]
    fn compact_output_leaves_out_what_php_restores() {
        let node = json_move!({
            "nodeType": "Stmt_ClassMethod",
            "attributes": Value::position(1, 2, 3, 4),
            "byRef": false,
            "params": [],
            "stmts": [],
            "returnType": null,
            "flags": 0
        });
        assert_eq!(
            serde_json::to_string(&Compact(&node)).unwrap(),
            r#"{"nodeType":"Stmt_ClassMethod","@":[1,2,3,4],"stmts":[],"flags":0}"#
        );
    }

    #[test]
    fn changing_a_clone_leaves_the_original_alone() {
        let original = json_move!({"node":{"args":[{"name":"kept"}]}});
        let mut copy = original.clone();
        copy["node"]["args"][0]["name"] = Value::Null;
        assert_eq!(original["node"]["args"][0]["name"], "kept");
        assert!(copy["node"]["args"][0]["name"].is_null());
        assert_ne!(original, copy);
    }
}
