//! JSON as Android reads it (kotlinx.serialization), which isn't quite serde_json's: a number or boolean may be in
//! quotes, `6e0` is a whole number and `6.0` isn't, text must be quoted, the last of two equal keys wins, a control
//! character in text is fine, and null for something that can't be is an error. Everything the devices say to each other
//! or keep on the server goes through here, so both apps take and refuse the same things (`docs/VECTORS.md`).
//!
//! - [`from_str`] / [`to_string`]: any type with serde's derive. An enum is an object whose `type` says which variant it
//!   is (`#[serde(rename)]` each), with the variant's fields beside it. Leave fields out with `skip_serializing_if`, or
//!   Android reads them as given.
//! - [`Value`]: JSON kept as it was written, for what's only carried along (numbers keep their spelling).
//!
//! Read from strangers, so nothing here panics, and depth and size are bounded.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use serde::de::value::StrDeserializer;
use serde::de::{self, DeserializeOwned, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use serde::ser::{self, Serialize};

/// Deeper than anything that's ever sent.
const DEPTH: usize = 64;
/// Values in one text: a queue of 50,000 songs has under two million.
const NODES: usize = 4_000_000;

/// What was wrong, in general terms: never any of what was read, which may be a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// serde's own messages may quote what was there ("invalid type: string \"hunter2\""), so only ours are kept.
impl de::Error for Error {
    fn custom<T: fmt::Display>(_: T) -> Error {
        Error("not what's expected".into())
    }
    fn missing_field(field: &'static str) -> Error {
        Error(format!("no {field}"))
    }
    fn unknown_variant(_: &str, _: &'static [&'static str]) -> Error {
        Error("a type that isn't known".into())
    }
}

impl ser::Error for Error {
    fn custom<T: fmt::Display>(m: T) -> Error {
        Error(m.to_string())
    }
}

fn err<T>(m: &str) -> Result<T, Error> {
    Err(Error(m.into()))
}

/// JSON as it was written, but for repeated keys (the last is kept, in the first's place).
#[derive(Clone, PartialEq, Eq)]
pub enum Value<'a> {
    /// A number, true, false, null, or any other word without quotes.
    Bare(Cow<'a, str>),
    Text(Cow<'a, str>),
    List(Vec<Value<'a>>),
    Map(Vec<(Cow<'a, str>, Value<'a>)>),
}

/// Its kind only: it may hold a password.
impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Value::Bare(_) => "Bare(…)",
            Value::Text(_) => "Text(…)",
            Value::List(_) => "List(…)",
            Value::Map(_) => "Map(…)",
        })
    }
}

impl<'a> Value<'a> {
    pub const NULL: Value<'static> = Value::Bare(Cow::Borrowed("null"));

    pub fn parse(text: &'a str) -> Result<Value<'a>, Error> {
        let mut r = Reader { text, at: 0, nodes: 0 };
        let v = r.value(0)?;
        r.space();
        if r.peek().is_some() { err("something after it") } else { Ok(v) }
    }

    pub fn text(s: impl Into<String>) -> Value<'static> {
        Value::Text(Cow::Owned(s.into()))
    }

    pub fn number(n: i64) -> Value<'static> {
        Value::Bare(Cow::Owned(n.to_string()))
    }

    pub fn bool(on: bool) -> Value<'static> {
        Value::Bare(Cow::Borrowed(if on { "true" } else { "false" }))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Bare(s) if s == "null")
    }

    pub fn get(&self, key: &str) -> Option<&Value<'a>> {
        self.as_map()?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn as_map(&self) -> Option<&[(Cow<'a, str>, Value<'a>)]> {
        if let Value::Map(m) = self { Some(m) } else { None }
    }

    pub fn as_list(&self) -> Option<&[Value<'a>]> {
        if let Value::List(l) = self { Some(l) } else { None }
    }

    pub fn as_text(&self) -> Option<&str> {
        if let Value::Text(s) = self { Some(s) } else { None }
    }

    /// Text or a bare word, but not null.
    pub fn as_word(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            Value::Bare(s) if s != "null" => Some(s),
            _ => None,
        }
    }

    /// A whole number, in quotes or not.
    pub fn as_long(&self) -> Option<i64> {
        long(self.as_word()?).ok()
    }

    pub fn into_owned(self) -> Value<'static> {
        match self {
            Value::Bare(s) => Value::Bare(Cow::Owned(s.into_owned())),
            Value::Text(s) => Value::Text(Cow::Owned(s.into_owned())),
            Value::List(l) => Value::List(l.into_iter().map(Value::into_owned).collect()),
            Value::Map(m) => {
                Value::Map(m.into_iter().map(|(k, v)| (Cow::Owned(k.into_owned()), v.into_owned())).collect())
            }
        }
    }

    /// The error for a value of the wrong kind.
    pub fn wrong(&self) -> Error {
        Error("not what's expected".into())
    }

    /// The same values, whatever order the keys are in.
    pub fn same(&self, other: &Value<'_>) -> bool {
        match (self, other) {
            (Value::Bare(a), Value::Bare(b)) | (Value::Text(a), Value::Text(b)) => a == b,
            (Value::List(a), Value::List(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same(b)),
            (Value::Map(a), Value::Map(b)) if a.len() == b.len() => {
                let b: HashMap<&str, &Value<'_>> = b.iter().map(|(k, v)| (&**k, v)).collect();
                a.iter().all(|(k, v)| b.get(&**k).is_some_and(|o| v.same(o)))
            }
            _ => false,
        }
    }
}

/// Written out as JSON.
impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::new();
        self.write(&mut s);
        f.write_str(&s)
    }
}

impl Value<'_> {
    fn write(&self, out: &mut String) {
        match self {
            Value::Bare(s) => out.push_str(s),
            Value::Text(s) => quote(out, s),
            Value::List(l) => {
                out.push('[');
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Value::Map(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(out, k);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    nodes: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.at = self.at.saturating_add(1);
        Some(b)
    }

    /// `at` only ever stops at a whole character, but a slice that didn't would be an error, not a panic.
    fn since(&self, from: usize) -> Result<&'a str, Error> {
        self.text.get(from..self.at).ok_or_else(|| Error("half a character".into()))
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.next();
        }
    }

    fn token(&mut self, b: u8) -> Result<(), Error> {
        self.space();
        if self.next() == Some(b) { Ok(()) } else { err("not JSON") }
    }

    fn value(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > NODES {
            return err("too much of it");
        }
        self.space();
        match self.peek() {
            Some(b'{') if depth < DEPTH => self.map(depth),
            Some(b'[') if depth < DEPTH => self.list(depth),
            Some(b'{' | b'[') => err("too deep"),
            Some(b'"') => Ok(Value::Text(self.string()?)),
            _ => {
                let from = self.at;
                while self
                    .peek()
                    .is_some_and(|b| b > b' ' && !matches!(b, b',' | b':' | b'[' | b']' | b'{' | b'}' | b'"' | b'\\'))
                {
                    self.next();
                }
                if self.at == from { err("not JSON") } else { Ok(Value::Bare(Cow::Borrowed(self.since(from)?))) }
            }
        }
    }

    fn list(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        self.token(b'[')?;
        let mut out = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.next();
            return Ok(Value::List(out));
        }
        loop {
            out.push(self.value(depth.saturating_add(1))?);
            self.space();
            match self.next() {
                Some(b',') => {}
                Some(b']') => return Ok(Value::List(out)),
                _ => return err("not JSON"),
            }
        }
    }

    fn map(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        self.token(b'{')?;
        let mut out: Vec<(Cow<'a, str>, Value<'a>)> = Vec::new();
        // Only worth having once there are too many keys to look through.
        let mut places: HashMap<Cow<'a, str>, usize> = HashMap::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.next();
            return Ok(Value::Map(out));
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return err("a key without quotes");
            }
            let key = self.string()?;
            self.token(b':')?;
            let v = self.value(depth.saturating_add(1))?;
            let was = if out.len() < 32 {
                out.iter().position(|(k, _)| *k == key)
            } else {
                if places.is_empty() {
                    places.extend(out.iter().enumerate().map(|(i, (k, _))| (k.clone(), i)));
                }
                places.get(&key).copied()
            };
            match was.and_then(|i| out.get_mut(i)) {
                Some(slot) => slot.1 = v,
                None => {
                    if !places.is_empty() {
                        places.insert(key.clone(), out.len());
                    }
                    out.push((key, v));
                }
            }
            self.space();
            match self.next() {
                Some(b',') => {}
                Some(b'}') => return Ok(Value::Map(out)),
                _ => return err("not JSON"),
            }
        }
    }

    /// At its opening quote.
    fn string(&mut self) -> Result<Cow<'a, str>, Error> {
        self.next();
        let mut from = self.at;
        let mut out: Option<String> = None;
        loop {
            match self.peek() {
                None => return err("text without an end"),
                Some(b'"') => {
                    let last = self.since(from)?;
                    self.next();
                    return Ok(match out {
                        Some(s) => Cow::Owned(s + last),
                        None => Cow::Borrowed(last),
                    });
                }
                Some(b'\\') => {
                    let s = out.get_or_insert_default();
                    s.push_str(self.text.get(from..self.at).unwrap_or_default());
                    self.next();
                    let c = self.escape()?;
                    out.get_or_insert_default().push(c);
                    from = self.at;
                }
                Some(_) => {
                    self.next();
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char, Error> {
        Ok(match self.next() {
            Some(b'n') => '\n',
            Some(b't') => '\t',
            Some(b'r') => '\r',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'u') => {
                let first = self.unit()?;
                if (0xd800..0xdc00).contains(&first)
                    && self.text.as_bytes().get(self.at..self.at.saturating_add(2)) == Some(br"\u")
                {
                    let back = self.at;
                    self.at = self.at.saturating_add(2);
                    let second = self.unit()?;
                    if let Some(Ok(c)) = char::decode_utf16([first, second]).next() {
                        return Ok(c);
                    }
                    self.at = back;
                }
                // Half a pair: Java writes it out as "?".
                char::from_u32(first.into()).unwrap_or('?')
            }
            _ => return err("an escape that isn't one"),
        })
    }

    fn unit(&mut self) -> Result<u16, Error> {
        let mut n: u16 = 0;
        for _ in 0..4 {
            let Some(d) = self.next().and_then(|b| char::from(b).to_digit(16)) else {
                return err("an escape that isn't one");
            };
            n = n.wrapping_shl(4) | u16::try_from(d).unwrap_or_default();
        }
        Ok(n)
    }
}

/// kotlinx's whole numbers: noughts in front and an exponent are fine, a point isn't.
fn long(s: &str) -> Result<i64, Error> {
    const BAD: &str = "not a whole number";
    let (negative, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (digits, exponent) = match digits.split_once(['e', 'E']) {
        Some((d, e)) => (d, Some(e)),
        None => (digits, None),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return err(BAD);
    }
    // Built up below nought, so i64::MIN can be read.
    let mut n: i64 = 0;
    for b in digits.bytes() {
        let d = i64::from(b.saturating_sub(b'0'));
        n = n.checked_mul(10).and_then(|n| n.checked_sub(d)).ok_or_else(|| Error(BAD.into()))?;
    }
    if let Some(e) = exponent {
        let (up, e) = match e.strip_prefix('-') {
            Some(rest) => (false, rest),
            None => (true, e.strip_prefix('+').unwrap_or(e)),
        };
        if !e.bytes().all(|b| b.is_ascii_digit()) {
            return err(BAD);
        }
        let e: u32 = if e.is_empty() { 0 } else { e.parse().unwrap_or(u32::MAX) };
        for _ in 0..e.min(20) {
            if n == 0 {
                break;
            }
            n = if up {
                n.checked_mul(10)
            } else if n.checked_rem(10) == Some(0) {
                n.checked_div(10)
            } else {
                None
            }
            .ok_or_else(|| Error(BAD.into()))?;
        }
    }
    if negative { Ok(n) } else { n.checked_neg().ok_or_else(|| Error(BAD.into())) }
}

/// Reads `text` as Android would.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, Error> {
    from_value(&Value::parse(text)?)
}

pub fn from_value<T: DeserializeOwned>(v: &Value<'_>) -> Result<T, Error> {
    T::deserialize(De(v))
}

#[derive(Clone, Copy)]
struct De<'v, 'a>(&'v Value<'a>);

impl De<'_, '_> {
    fn long(self) -> Result<i64, Error> {
        match self.0 {
            Value::Bare(s) | Value::Text(s) => long(s),
            _ => err("not a number"),
        }
    }

    fn int<T: TryFrom<i64>>(self) -> Result<T, Error> {
        T::try_from(self.long()?).map_err(|_| Error("a number too big".into()))
    }

    fn str(&self) -> Result<&str, Error> {
        if let Value::Text(s) = self.0 { Ok(s) } else { err("not text") }
    }

    /// As Java reads one: spaces round it and a `d` or `f` after it are fine. Not infinity, nor NaN.
    fn float(self) -> Result<f64, Error> {
        let (Value::Bare(s) | Value::Text(s)) = self.0 else { return err("not a number") };
        let s = s.trim_matches(|c: char| c <= ' ');
        s.strip_suffix(['d', 'D', 'f', 'F'])
            .unwrap_or(s)
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| Error("not a number".into()))
    }

    fn float32(self) -> Result<f32, Error> {
        let (Value::Bare(s) | Value::Text(s)) = self.0 else { return err("not a number") };
        let s = s.trim_matches(|c: char| c <= ' ');
        s.strip_suffix(['d', 'D', 'f', 'F'])
            .unwrap_or(s)
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| Error("not a number".into()))
    }
}

macro_rules! ints {
    ($($f:ident $v:ident $t:ty)*) => { $(
        fn $f<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
            v.$v(self.int::<$t>()?)
        }
    )* };
}

impl<'de> de::Deserializer<'de> for De<'_, '_> {
    type Error = Error;

    ints! {
        deserialize_i8 visit_i8 i8
        deserialize_i16 visit_i16 i16
        deserialize_i32 visit_i32 i32
        deserialize_i64 visit_i64 i64
        deserialize_u8 visit_u8 u8
        deserialize_u16 visit_u16 u16
        deserialize_u32 visit_u32 u32
        deserialize_u64 visit_u64 u64
    }

    /// Nothing here should be of a kind that has to guess: text and numbers aren't told apart as Android does then.
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        err("a type this can't read")
    }

    fn deserialize_bool<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Bare(s) | Value::Text(s) if s.eq_ignore_ascii_case("true") => v.visit_bool(true),
            Value::Bare(s) | Value::Text(s) if s.eq_ignore_ascii_case("false") => v.visit_bool(false),
            _ => err("not true or false"),
        }
    }

    fn deserialize_f32<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_f32(self.float32()?)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_f64(self.float()?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_str(self.str()?)
    }

    fn deserialize_string<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_str(self.str()?)
    }

    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        if self.0.is_null() { v.visit_none() } else { v.visit_some(self) }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, Error> {
        v.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::List(l) => v.visit_seq(Items(l.iter())),
            _ => err("not a list"),
        }
    }

    fn deserialize_map<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Map(m) => v.visit_map(Fields { left: m.iter(), value: None }),
            _ => err("not an object"),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        v: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_map(v)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        v: V,
    ) -> Result<V::Value, Error> {
        match self.0.get("type") {
            Some(Value::Text(t)) => v.visit_enum(Variant { name: t, of: self }),
            _ => err("no type"),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Error> {
        v.visit_unit()
    }

    serde::forward_to_deserialize_any! { char bytes byte_buf unit unit_struct tuple tuple_struct identifier }
}

struct Items<'v, 'a>(std::slice::Iter<'v, Value<'a>>);

impl<'de> SeqAccess<'de> for Items<'_, '_> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        self.0.next().map(|v| seed.deserialize(De(v))).transpose()
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

struct Fields<'v, 'a> {
    left: std::slice::Iter<'v, (Cow<'a, str>, Value<'a>)>,
    value: Option<&'v Value<'a>>,
}

impl<'de> MapAccess<'de> for Fields<'_, '_> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        let Some((k, v)) = self.left.next() else { return Ok(None) };
        self.value = Some(v);
        seed.deserialize(StrDeserializer::new(k)).map(Some)
    }
    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Error> {
        match self.value.take() {
            Some(v) => seed.deserialize(De(v)),
            None => err("a value without a key"),
        }
    }
}

struct Variant<'v, 'a> {
    name: &'v str,
    of: De<'v, 'a>,
}

impl<'de> EnumAccess<'de> for Variant<'_, '_> {
    type Error = Error;
    type Variant = Self;
    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, Self), Error> {
        Ok((seed.deserialize(StrDeserializer::new(self.name))?, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'_, '_> {
    type Error = Error;
    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self.of)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value, Error> {
        err("a type this can't read")
    }
    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], v: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_map(self.of, v)
    }
}

/// Any value at all, passed over: for checking only the shape around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skip;

impl<'de> de::Deserialize<'de> for Skip {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Skip, D::Error> {
        de::IgnoredAny::deserialize(d).map(|_| Skip)
    }
}

/// For a field that may be null but must be there: `#[serde(deserialize_with = "json::given")]`.
pub fn given<'de, D: de::Deserializer<'de>, T: de::Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    de::Deserialize::deserialize(d)
}

/// For `skip_serializing_if`: at its default, so Android would leave it out too.
pub fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Writes it as Android can read it.
pub fn to_string<T: Serialize + ?Sized>(v: &T) -> Result<String, Error> {
    let mut out = String::new();
    v.serialize(Ser { out: &mut out, tag: None })?;
    Ok(out)
}

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Ser<'o> {
    out: &'o mut String,
    /// The variant whose fields come next.
    tag: Option<&'static str>,
}

impl<'o> Ser<'o> {
    fn bare(self, v: impl fmt::Display) -> Result<(), Error> {
        self.out.push_str(&v.to_string());
        Ok(())
    }

    fn open(self) -> Parts<'o> {
        self.out.push('{');
        let mut p = Parts { out: self.out, first: true, end: '}' };
        if let Some(t) = self.tag {
            p.key("type");
            quote(p.out, t);
        }
        p
    }
}

struct Parts<'o> {
    out: &'o mut String,
    first: bool,
    end: char,
}

impl Parts<'_> {
    fn next(&mut self) {
        if !std::mem::take(&mut self.first) {
            self.out.push(',');
        }
    }

    fn key(&mut self, k: &str) {
        self.next();
        quote(self.out, k);
        self.out.push(':');
    }

    fn put<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        v.serialize(Ser { out: self.out, tag: None })
    }
}

macro_rules! bare {
    ($($f:ident $t:ty)*) => { $( fn $f(self, v: $t) -> Result<(), Error> { self.bare(v) } )* };
}

impl<'o> ser::Serializer for Ser<'o> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Parts<'o>;
    type SerializeTuple = Parts<'o>;
    type SerializeTupleStruct = ser::Impossible<(), Error>;
    type SerializeTupleVariant = ser::Impossible<(), Error>;
    type SerializeMap = Parts<'o>;
    type SerializeStruct = Parts<'o>;
    type SerializeStructVariant = Parts<'o>;

    bare! {
        serialize_bool bool serialize_i8 i8 serialize_i16 i16 serialize_i32 i32 serialize_i64 i64
        serialize_u8 u8 serialize_u16 u16 serialize_u32 u32 serialize_u64 u64
    }

    fn serialize_f32(self, v: f32) -> Result<(), Error> {
        if v.is_finite() { self.bare(v) } else { err("not a number") }
    }
    fn serialize_f64(self, v: f64) -> Result<(), Error> {
        if v.is_finite() { self.bare(v) } else { err("not a number") }
    }
    fn serialize_char(self, v: char) -> Result<(), Error> {
        quote(self.out, v.encode_utf8(&mut [0; 4]));
        Ok(())
    }
    fn serialize_str(self, v: &str) -> Result<(), Error> {
        quote(self.out, v);
        Ok(())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Error> {
        err("bytes aren't JSON")
    }
    fn serialize_none(self) -> Result<(), Error> {
        self.bare("null")
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Error> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Error> {
        self.bare("null")
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Error> {
        ser::SerializeStruct::end(self.open())
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, name: &'static str) -> Result<(), Error> {
        ser::SerializeStruct::end(Ser { tag: Some(name), ..self }.open())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Result<(), Error> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        v: &T,
    ) -> Result<(), Error> {
        v.serialize(Ser { tag: Some(name), ..self })
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Parts<'o>, Error> {
        self.out.push('[');
        Ok(Parts { out: self.out, first: true, end: ']' })
    }
    fn serialize_tuple(self, n: usize) -> Result<Parts<'o>, Error> {
        self.serialize_seq(Some(n))
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeTupleStruct, Error> {
        err("a type this can't write")
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        err("a type this can't write")
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Parts<'o>, Error> {
        Ok(self.open())
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Parts<'o>, Error> {
        Ok(self.open())
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        _: usize,
    ) -> Result<Parts<'o>, Error> {
        Ok(Ser { tag: Some(name), ..self }.open())
    }
}

impl ser::SerializeSeq for Parts<'_> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        self.next();
        self.put(v)
    }
    fn end(self) -> Result<(), Error> {
        self.out.push(self.end);
        Ok(())
    }
}

impl ser::SerializeTuple for Parts<'_> {
    type Ok = ();
    type Error = Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        ser::SerializeSeq::serialize_element(self, v)
    }
    fn end(self) -> Result<(), Error> {
        ser::SerializeSeq::end(self)
    }
}

impl ser::SerializeMap for Parts<'_> {
    type Ok = ();
    type Error = Error;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, k: &T) -> Result<(), Error> {
        self.next();
        let mut key = String::new();
        k.serialize(Ser { out: &mut key, tag: None })?;
        if !key.starts_with('"') {
            return err("a key that isn't text");
        }
        self.out.push_str(&key);
        self.out.push(':');
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
        self.put(v)
    }
    fn end(self) -> Result<(), Error> {
        ser::SerializeSeq::end(self)
    }
}

impl ser::SerializeStruct for Parts<'_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, k: &'static str, v: &T) -> Result<(), Error> {
        self.key(k);
        self.put(v)
    }
    fn end(self) -> Result<(), Error> {
        ser::SerializeSeq::end(self)
    }
}

impl ser::SerializeStructVariant for Parts<'_> {
    type Ok = ();
    type Error = Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, k: &'static str, v: &T) -> Result<(), Error> {
        ser::SerializeStruct::serialize_field(self, k, v)
    }
    fn end(self) -> Result<(), Error> {
        ser::SerializeSeq::end(self)
    }
}
