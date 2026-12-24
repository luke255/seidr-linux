//! Reading what servers really send: a null, a number where text should be, a field of the wrong kind. Each becomes
//! the field's default rather than failing the whole reply. Only an id has to be there.

use std::fmt;
use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserialize, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};

enum Scalar {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Other,
}

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Scalar, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("anything")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Scalar, E> {
                Ok(Scalar::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Scalar, E> {
                Ok(Scalar::Int(v))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Scalar, E> {
                Ok(i64::try_from(v).map_or(Scalar::Other, Scalar::Int))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Scalar, E> {
                Ok(Scalar::Float(v))
            }
            fn visit_str<E>(self, v: &str) -> Result<Scalar, E> {
                Ok(Scalar::Text(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> Result<Scalar, E> {
                Ok(Scalar::Text(v))
            }
            fn visit_unit<E>(self) -> Result<Scalar, E> {
                Ok(Scalar::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Scalar, A::Error> {
                while a.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Scalar::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Scalar, A::Error> {
                while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Scalar::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// Text. A song called 1999 comes as a number from some servers.
pub fn text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Scalar::deserialize(d)? {
        Scalar::Text(s) => Some(s),
        Scalar::Int(n) => Some(n.to_string()),
        Scalar::Float(n) => Some(n.to_string()),
        Scalar::Bool(b) => Some(b.to_string()),
        Scalar::Other => None,
    })
}

/// [`text`], or nothing written.
pub fn words<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(text(d)?.unwrap_or_default())
}

/// The one field a thing can't do without. A row lacking it fails the reply: leaving it out would pass off a short
/// list as a whole one.
pub fn id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    text(d)?.filter(|s| !s.is_empty()).ok_or_else(|| D::Error::custom("no id"))
}

pub fn decimal<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(match Scalar::deserialize(d)? {
        Scalar::Text(s) => s.trim().parse().ok(),
        Scalar::Int(n) => Some(n as f64),
        Scalar::Float(n) => Some(n),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite()))
}

/// A whole number that fits, or None.
pub fn int<'de, D: Deserializer<'de>, N: TryFrom<i64>>(d: D) -> Result<Option<N>, D::Error> {
    let whole = |f: f64| (f.is_finite() && f.abs() < 9e15).then_some(f as i64);
    Ok(match Scalar::deserialize(d)? {
        Scalar::Text(s) => s.trim().parse().ok().or_else(|| s.trim().parse().ok().and_then(whole)),
        Scalar::Int(n) => Some(n),
        Scalar::Float(n) => whole(n),
        _ => None,
    }
    .and_then(|n| N::try_from(n).ok()))
}

/// A whole number, 0 if there isn't one.
pub fn count<'de, D: Deserializer<'de>, N: TryFrom<i64> + Default>(d: D) -> Result<N, D::Error> {
    Ok(int(d)?.unwrap_or_default())
}

pub fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Scalar::deserialize(d)? {
        Scalar::Bool(b) => b,
        Scalar::Text(s) => s.trim().eq_ignore_ascii_case("true"),
        Scalar::Int(n) => n == 1,
        _ => false,
    })
}

/// None unless it's an object. What's inside has to read.
pub fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    struct V<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
        type Value = Option<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<Option<T>, A::Error> {
            T::deserialize(MapAccessDeserializer::new(a)).map(Some)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Option<T>, A::Error> {
            while a.next_element::<IgnoredAny>()?.is_some() {}
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_bool<E>(self, _: bool) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_i64<E>(self, _: i64) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Option<T>, E> {
            Ok(None)
        }
        fn visit_str<E>(self, _: &str) -> Result<Option<T>, E> {
            Ok(None)
        }
    }
    d.deserialize_any(V(PhantomData))
}

/// A list, empty for a null; one thing on its own counts as a list of it (servers that turn XML into JSON). Every row
/// has to read: see [`id`].
pub fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct V<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(v) = a.next_element()? {
                out.push(v);
            }
            Ok(out)
        }
        fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<Vec<T>, A::Error> {
            T::deserialize(MapAccessDeserializer::new(a)).map(|v| vec![v])
        }
        fn visit_unit<E>(self) -> Result<Vec<T>, E> {
            Ok(vec![])
        }
        fn visit_str<E: Error>(self, v: &str) -> Result<Vec<T>, E> {
            if v.is_empty() { Ok(vec![]) } else { Err(E::custom("text where a list should be")) }
        }
    }
    d.deserialize_any(V(PhantomData))
}

/// A list of words, leaving out anything else.
pub fn texts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(transparent)]
    struct Word(#[serde(deserialize_with = "text")] Option<String>);
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of words")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Vec<String>, A::Error> {
            let mut out = Vec::new();
            while let Some(Word(v)) = a.next_element()? {
                out.extend(v);
            }
            Ok(out)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Vec<String>, A::Error> {
            while a.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(vec![])
        }
        fn visit_unit<E>(self) -> Result<Vec<String>, E> {
            Ok(vec![])
        }
        fn visit_str<E>(self, v: &str) -> Result<Vec<String>, E> {
            Ok(if v.is_empty() { vec![] } else { vec![v.to_owned()] })
        }
    }
    d.deserialize_any(V)
}
