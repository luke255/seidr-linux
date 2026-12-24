//! What the tests of everything devices share have in common: the recorded vectors, and a random that repeats.

use serde::Serialize;
use serde::de::DeserializeOwned;
pub(crate) use serde_json::{Value as Json, json};

use super::json;
use super::text::unhex;

pub(crate) struct Vectors(Json);

impl Vectors {
    pub fn of(file: &str) -> Vectors {
        let path = format!("{}/../../vectors/{file}", env!("CARGO_MANIFEST_DIR"));
        Vectors(serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
    }

    pub fn shared(&self, name: &str) -> &Json {
        assert!(self.0.get(name).is_some(), "no {name}");
        &self.0[name]
    }

    pub fn cases(&self) -> &[Json] {
        self.0["cases"].as_array().unwrap()
    }
}

/// Reads it as the app would, from its text.
pub(crate) fn read<T: DeserializeOwned>(v: &Json) -> T {
    json::from_str(&v.to_string()).unwrap_or_else(|e| panic!("{e}: {v}"))
}

pub(crate) fn written<T: Serialize>(v: &T) -> Json {
    serde_json::from_str(&json::to_string(v).unwrap()).unwrap()
}

/// `v` has everything `part` has. Numbers are the same if their values are.
pub(crate) fn has(v: &Json, part: &Json) -> bool {
    match (v, part) {
        (Json::Object(a), Json::Object(b)) => b.iter().all(|(k, b)| a.get(k).is_some_and(|a| has(a, b))),
        (Json::Array(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| has(a, b)),
        (Json::Number(a), Json::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        _ => v == part,
    }
}

pub(crate) fn text(v: &Json) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not text: {v}"))
}

pub(crate) fn long(v: &Json) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not a number: {v}"))
}

pub(crate) fn int(v: &Json) -> i32 {
    long(v).try_into().unwrap()
}

pub(crate) fn place(v: &Json) -> usize {
    long(v).try_into().unwrap()
}

pub(crate) fn yes(v: &Json) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("not yes or no: {v}"))
}

pub(crate) fn bytes(v: &Json) -> Vec<u8> {
    unhex(text(v)).unwrap()
}

pub(crate) fn fixed<const N: usize>(v: &Json) -> [u8; N] {
    bytes(v).try_into().unwrap()
}

pub(crate) fn texts(v: &Json) -> Vec<&str> {
    v.as_array().unwrap().iter().map(text).collect()
}

/// splitmix64: the same run every time, so a failure can be had again from its seed.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn bytes<const N: usize>(&mut self) -> [u8; N] {
        std::array::from_fn(|_| self.next() as u8)
    }
}
