//! Decoding a node tree straight into typed values, without a JSON tree.

use std::fmt;

use serde::de::value::{BorrowedStrDeserializer, StrDeserializer};
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, SeqAccess,
    Visitor,
};

use crate::node::{MapEntry, Node, NodeKind};

impl Node {
    /// Decodes the node into `T`.
    ///
    /// The result is the value `serde_json` decodes from `to_json`, so a
    /// caller can decode this way first and fall back to the JSON form, which
    /// reports the error with its path. `None` means that fallback is needed.
    pub fn decode<T: DeserializeOwned>(&self) -> Option<T> {
        T::deserialize(NodeDeserializer { node: self }).ok()
    }
}

#[derive(Debug)]
struct Mismatch;

impl fmt::Display for Mismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the node does not decode directly")
    }
}

impl std::error::Error for Mismatch {}

impl de::Error for Mismatch {
    fn custom<T: fmt::Display>(_message: T) -> Self {
        Self
    }
}

#[derive(Clone, Copy)]
struct NodeDeserializer<'de> {
    node: &'de Node,
}

impl<'de> NodeDeserializer<'de> {
    fn peeled(self) -> &'de Node {
        let mut node = self.node;
        while let NodeKind::Tagged { value, .. } = &node.kind {
            node = value.as_ref();
        }
        node
    }
}

impl<'de> Deserializer<'de> for NodeDeserializer<'de> {
    type Error = Mismatch;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Mismatch> {
        match &self.node.kind {
            NodeKind::Null => visitor.visit_unit(),
            NodeKind::Bool(value) => visitor.visit_bool(*value),
            NodeKind::Int(value) => visitor.visit_i64(*value),
            NodeKind::Float(value) if value.is_finite() => visitor.visit_f64(*value),
            NodeKind::Float(_) => Err(Mismatch),
            NodeKind::String(value) => visitor.visit_borrowed_str(value),
            NodeKind::Seq(items) => visitor.visit_seq(SeqDecoder {
                items: items.iter(),
            }),
            NodeKind::Map(entries) => visitor.visit_map(MapDecoder {
                entries: entries.iter(),
                value: None,
            }),
            NodeKind::Tagged { value, .. } => NodeDeserializer {
                node: value.as_ref(),
            }
            .deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Mismatch> {
        match &self.peeled().kind {
            NodeKind::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Mismatch> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Mismatch> {
        match &self.peeled().kind {
            NodeKind::String(value) => {
                let access: StrDeserializer<'_, Mismatch> = value.as_str().into_deserializer();
                visitor.visit_enum(access)
            }
            _ => Err(Mismatch),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}

struct SeqDecoder<'de> {
    items: std::slice::Iter<'de, Node>,
}

impl<'de> SeqAccess<'de> for SeqDecoder<'de> {
    type Error = Mismatch;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Mismatch> {
        self.items
            .next()
            .map(|node| seed.deserialize(NodeDeserializer { node }))
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

struct MapDecoder<'de> {
    entries: std::slice::Iter<'de, MapEntry>,
    value: Option<&'de Node>,
}

impl<'de> MapAccess<'de> for MapDecoder<'de> {
    type Error = Mismatch;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Mismatch> {
        let Some(entry) = self.entries.next() else {
            return Ok(None);
        };
        self.value = Some(&entry.value);
        seed.deserialize(BorrowedStrDeserializer::<Mismatch>::new(entry.key.as_str()))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Mismatch> {
        let node = self.value.take().ok_or(Mismatch)?;
        seed.deserialize(NodeDeserializer { node })
    }
}
