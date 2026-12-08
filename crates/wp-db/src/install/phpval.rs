//! Small helpers for values WordPress stores with `maybe_serialize`.

use crate::error::Error;
use wp_core::php::{MaybeSerialized, PhpKey, PhpValue, maybe_serialize};

pub(crate) fn key(text: &str) -> PhpKey {
    PhpKey::String(text.as_bytes().to_vec())
}

pub(crate) fn string(text: &str) -> PhpValue {
    PhpValue::String(text.as_bytes().to_vec())
}

pub(crate) fn stored(value: &PhpValue) -> Result<String, Error> {
    let bytes = match maybe_serialize(value) {
        MaybeSerialized::Serialized(bytes) => bytes,
        MaybeSerialized::Value(PhpValue::String(bytes)) => bytes.to_vec(),
        MaybeSerialized::Value(PhpValue::Int(number)) => number.to_string().into_bytes(),
        MaybeSerialized::Value(PhpValue::Bool(true)) => b"1".to_vec(),
        MaybeSerialized::Value(PhpValue::Bool(false) | PhpValue::Null) => Vec::new(),
        MaybeSerialized::Value(_) => {
            return Err(Error::Message(
                "option value cannot be stored as text".into(),
            ));
        }
    };
    String::from_utf8(bytes).map_err(|_| Error::Message("option value is not UTF-8".into()))
}

pub(crate) const EMPTY_ARRAY: &str = "a:0:{}";
