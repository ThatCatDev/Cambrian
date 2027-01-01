//! Reads Cambrian's types from values shaped the way an app's calls arrive
//! in a web browser.
//!
//! An app run by a web browser's own engine hands over JavaScript values:
//! an enum is its name as the interface spells it (`"text-input"`), a
//! variant is `{ tag, val }`, and a record's fields are in camel case.
//! Cambrian's types are the Rust ones generated from the same interface
//! (`TextInput`, `font_size`). This is a `serde` deserializer that tells
//! them to each other by what the type being read says its variants and
//! fields are called, so that no type needs a second description.

use serde::de::value::StrDeserializer;
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error as _, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;
use serde_json::{Map, Value};

type Error = serde_json::Error;

/// Reads a `T` from `value`.
pub fn read<'de, T: serde::Deserialize<'de>>(value: &'de Value) -> Result<T, Error> {
    T::deserialize(Shaped(value))
}

struct Shaped<'de>(&'de Value);

/// A name without what the two spellings differ in: case and separators.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Which of `names` is `written`, however it is spelled.
fn named(names: &'static [&'static str], written: &str) -> Option<&'static str> {
    let written = plain(written);
    names.iter().copied().find(|name| plain(name) == written)
}

static NOTHING: Value = Value::Null;

impl<'de> Deserializer<'de> for Shaped<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(*value),
            Value::Number(number) => match (number.as_u64(), number.as_i64(), number.as_f64()) {
                (Some(value), _, _) => visitor.visit_u64(value),
                (_, Some(value), _) => visitor.visit_i64(value),
                (_, _, Some(value)) => visitor.visit_f64(value),
                _ => Err(Error::custom("a number that is not one")),
            },
            Value::String(text) => visitor.visit_borrowed_str(text),
            Value::Array(items) => visitor.visit_seq(Items(items.iter())),
            Value::Object(fields) => visitor.visit_map(Fields::of(fields, None)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    /// A whole number may arrive written as a fraction that is one.
    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0.as_f64() {
            Some(value) if value.fract() == 0.0 && value >= 0.0 => visitor.visit_u64(value as u64),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(written) => visitor.visit_map(Fields::of(written, Some(fields))),
            // A record of nothing but absent fields.
            Value::Null => visitor.visit_map(Fields::none()),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let unknown = |written: &str| Error::custom(format!("`{written}` is not a {name}"));
        let (written, inside) = match self.0 {
            Value::String(written) => (written, &NOTHING),
            Value::Object(fields) => match (fields.get("tag"), fields.len()) {
                (Some(Value::String(tag)), _) => (tag, fields.get("val").unwrap_or(&NOTHING)),
                (None, 1) => fields.iter().next().ok_or_else(|| unknown("{}"))?,
                _ => return Err(unknown("what was given")),
            },
            _ => return Err(unknown("what was given")),
        };
        let variant = named(variants, written).ok_or_else(|| unknown(written))?;
        visitor.visit_enum(Case(variant, inside))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u64 u128 f32 f64 char str string bytes
        byte_buf unit unit_struct newtype_struct seq tuple tuple_struct map
        identifier ignored_any
    }
}

struct Items<'de>(std::slice::Iter<'de, Value>);

impl<'de> SeqAccess<'de> for Items<'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|item| seed.deserialize(Shaped(item)))
            .transpose()
    }
}

/// The fields of a record, each under the name the type gives it.
struct Fields<'de> {
    written: Option<serde_json::map::Iter<'de>>,
    names: Option<&'static [&'static str]>,
    value: Option<&'de Value>,
}

impl<'de> Fields<'de> {
    fn of(written: &'de Map<String, Value>, names: Option<&'static [&'static str]>) -> Self {
        Self {
            written: Some(written.iter()),
            names,
            value: None,
        }
    }

    fn none() -> Self {
        Self {
            written: None,
            names: None,
            value: None,
        }
    }
}

impl<'de> MapAccess<'de> for Fields<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some(written) = self.written.as_mut() else {
            return Ok(None);
        };
        for (key, value) in written {
            // A field the type does not have is passed over, as a field
            // left out is: an absent option is written either way.
            let key = match self.names {
                Some(names) => match named(names, key) {
                    Some(name) => name,
                    None => continue,
                },
                None => key.as_str(),
            };
            self.value = Some(value);
            let key: StrDeserializer<'_, Error> = key.into_deserializer();
            return seed.deserialize(key).map(Some);
        }
        Ok(None)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(Shaped(self.value.take().unwrap_or(&NOTHING)))
    }
}

/// One case of a variant, and what is inside it.
struct Case<'de>(&'static str, &'de Value);

impl<'de> EnumAccess<'de> for Case<'de> {
    type Error = Error;
    type Variant = Shaped<'de>;

    fn variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<(T::Value, Shaped<'de>), Error> {
        let name: StrDeserializer<'_, Error> = self.0.into_deserializer();
        Ok((seed.deserialize(name)?, Shaped(self.1)))
    }
}

impl<'de> VariantAccess<'de> for Shaped<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_struct("", fields, visitor)
    }
}

#[cfg(test)]
mod tests {
    use platform_core::{Color, Direction, Event, Length, Mutation, NodeKind, Point, StyleProp};
    use serde_json::json;

    use super::*;

    #[test]
    fn a_call_is_read_as_the_change_it_asks_for() {
        let written = json!({ "CreateNode": { "id": 3, "kind": "text-input" } });
        let change: Mutation = read(&written).unwrap();
        assert_eq!(
            change,
            Mutation::CreateNode {
                id: 3,
                kind: NodeKind::TextInput
            }
        );

        let written = json!({ "SetStyle": { "id": 3, "style": [
            { "tag": "direction", "val": "column" },
            { "tag": "width", "val": { "tag": "fraction", "val": 0.5 } },
            { "tag": "height", "val": { "tag": "auto" } },
            { "tag": "background", "val": { "r": 1, "g": 2, "b": 3, "a": 255 } },
        ] } });
        let change: Mutation = read(&written).unwrap();
        let style = vec![
            StyleProp::Direction(Direction::Column),
            StyleProp::Width(Length::Fraction(0.5)),
            StyleProp::Height(Length::Auto),
            StyleProp::Background(Color {
                r: 1,
                g: 2,
                b: 3,
                a: 255,
            }),
        ];
        assert_eq!(change, Mutation::SetStyle { id: 3, style });
    }

    #[test]
    fn an_absent_option_may_be_left_out_or_written_as_nothing() {
        let left_out: Mutation = read(&json!({ "SetLink": { "id": 1 } })).unwrap();
        let nothing: Mutation = read(&json!({ "SetLink": { "id": 1, "url": null } })).unwrap();
        assert_eq!(left_out, Mutation::SetLink { id: 1, url: None });
        assert_eq!(nothing, left_out);
    }

    #[test]
    fn what_the_type_does_not_have_is_refused() {
        assert!(read::<Mutation>(&json!({ "CreateNode": { "id": 1, "kind": "window" } })).is_err());
        assert!(read::<Mutation>(&json!({ "Explode": { "id": 1 } })).is_err());
        assert!(
            read::<Mutation>(&json!({ "CreateNode": { "id": "one", "kind": "box" } })).is_err()
        );
    }

    #[test]
    fn an_event_is_read_either_way_it_is_written() {
        let ours: Event = read(&json!({ "PointerMoved": { "x": 1.5, "y": 2 } })).unwrap();
        let theirs: Event =
            read(&json!({ "tag": "pointer-moved", "val": { "x": 1.5, "y": 2 } })).unwrap();
        assert_eq!(ours, Event::PointerMoved(Point { x: 1.5, y: 2.0 }));
        assert_eq!(theirs, ours);
        assert_eq!(
            read::<Event>(&json!({ "tag": "click" })).unwrap(),
            Event::Click
        );
    }
}
