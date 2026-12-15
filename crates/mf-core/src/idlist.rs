//! Compact ID list encoding: `"6-9,12,15-20"` (§4.4).

use crate::error::{ToolError, ToolResult};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use std::borrow::Cow;
use std::fmt;

/// A list of IDs. Accepts `"6-9,12"`, `[6,7,8,9,12]` or a single integer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdList(pub Vec<u32>);

/// Upper bound on the number of IDs a single range may expand to.
const MAX_RANGE: u64 = 1_000_000;

impl IdList {
    pub fn parse(s: &str) -> ToolResult<IdList> {
        let mut out = Vec::new();
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let bad = || {
                ToolError::invalid(format!("invalid ID list element '{part}' in \"{s}\""))
                    .hint("use the form \"6-9,12,15-20\" or a JSON array of integers")
            };
            if let Some((a, b)) = part.split_once('-') {
                let a: u32 = a.trim().parse().map_err(|_| bad())?;
                let b: u32 = b.trim().parse().map_err(|_| bad())?;
                if b < a || (b - a) as u64 > MAX_RANGE {
                    return Err(bad());
                }
                out.extend(a..=b);
            } else {
                out.push(part.parse().map_err(|_| bad())?);
            }
        }
        Ok(IdList(out))
    }

    /// Sorted, deduplicated IDs.
    pub fn sorted(&self) -> Vec<u32> {
        let mut v = self.0.clone();
        v.sort_unstable();
        v.dedup();
        v
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Format IDs as a compact sorted string with merged ranges.
pub fn format_ids<I: IntoIterator<Item = u32>>(ids: I) -> String {
    let mut v: Vec<u32> = ids.into_iter().collect();
    v.sort_unstable();
    v.dedup();
    let mut out = String::new();
    let mut i = 0;
    while i < v.len() {
        let start = v[i];
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        if !out.is_empty() {
            out.push(',');
        }
        let end = v[j];
        match end - start {
            0 => out.push_str(&start.to_string()),
            1 => out.push_str(&format!("{start},{end}")),
            _ => out.push_str(&format!("{start}-{end}")),
        }
        i = j + 1;
    }
    out
}

impl Serialize for IdList {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format_ids(self.0.iter().copied()))
    }
}

impl<'de> Deserialize<'de> for IdList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = IdList;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an ID list: \"6-9,12\", an array of integers, or an integer")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<IdList, E> {
                IdList::parse(v).map_err(|e| E::custom(e.message))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<IdList, E> {
                u32::try_from(v)
                    .map(|v| IdList(vec![v]))
                    .map_err(|_| E::custom("ID out of range"))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<IdList, E> {
                u32::try_from(v)
                    .map(|v| IdList(vec![v]))
                    .map_err(|_| E::custom("IDs must be non-negative"))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<IdList, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = seq.next_element::<u32>()? {
                    out.push(v);
                }
                Ok(IdList(out))
            }
        }
        d.deserialize_any(V)
    }
}

impl JsonSchema for IdList {
    fn schema_name() -> Cow<'static, str> {
        "IdList".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "ID list: a string like \"6-9,12,15-20\", an array of integers, or one integer",
            "anyOf": [
                { "type": "string" },
                { "type": "array", "items": { "type": "integer", "minimum": 0 } },
                { "type": "integer", "minimum": 0 }
            ]
        })
    }
}

/// An edge reference: an edge ID or a vertex pair `[a, b]` (order-independent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EdgeRef {
    Id(u32),
    Pair([u32; 2]),
}

impl JsonSchema for EdgeRef {
    fn schema_name() -> Cow<'static, str> {
        "EdgeRef".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "An edge: its vertex pair [a, b] (preferred) or its edge ID",
            "anyOf": [
                { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 2, "maxItems": 2 },
                { "type": "integer", "minimum": 0 }
            ]
        })
    }
}

/// A list of edges: `[[1,2],[2,3]]`, `[5, 6]` (edge IDs), or `"5-9"` (edge IDs).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct EdgeList(pub Vec<EdgeRef>);

impl<'de> Deserialize<'de> for EdgeList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            One(EdgeRef),
            List(Vec<EdgeRef>),
        }
        match Raw::deserialize(d).map_err(|_| {
            de::Error::custom(
                "expected edges as [[a,b],...] vertex pairs, edge IDs, or an ID list string",
            )
        })? {
            Raw::Str(s) => IdList::parse(&s)
                .map(|l| EdgeList(l.0.into_iter().map(EdgeRef::Id).collect()))
                .map_err(|e| de::Error::custom(e.message)),
            Raw::One(e) => Ok(EdgeList(vec![e])),
            Raw::List(v) => Ok(EdgeList(v)),
        }
    }
}

impl JsonSchema for EdgeList {
    fn schema_name() -> Cow<'static, str> {
        "EdgeList".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Edges: an array of vertex pairs [[a,b],...] (preferred), an array of edge IDs, or an edge-ID list string \"5-9\"",
            "anyOf": [
                { "type": "array", "items": { "anyOf": [
                    { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 2, "maxItems": 2 },
                    { "type": "integer", "minimum": 0 }
                ] } },
                { "type": "string" }
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_roundtrip() {
        let l = IdList::parse("6-9, 12,15-20").unwrap();
        assert_eq!(l.0, vec![6, 7, 8, 9, 12, 15, 16, 17, 18, 19, 20]);
        assert_eq!(format_ids(l.0), "6-9,12,15-20");
        assert_eq!(format_ids([3, 1, 2, 2, 7, 8]), "1-3,7,8");
        assert_eq!(format_ids(Vec::<u32>::new()), "");
    }

    #[test]
    fn rejects_garbage() {
        assert!(IdList::parse("a-3").is_err());
        assert!(IdList::parse("5-3").is_err());
    }

    #[test]
    fn deserializes_all_forms() {
        let a: IdList = serde_json::from_str("\"1-3\"").unwrap();
        let b: IdList = serde_json::from_str("[1,2,3]").unwrap();
        let c: IdList = serde_json::from_str("4").unwrap();
        assert_eq!(a, b);
        assert_eq!(c.0, vec![4]);
        let e: EdgeList = serde_json::from_str("[[1,2],5]").unwrap();
        assert_eq!(e.0, vec![EdgeRef::Pair([1, 2]), EdgeRef::Id(5)]);
    }
}
