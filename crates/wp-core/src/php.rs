//! PHP `serialize` / `unserialize` and WordPress's `maybe_*` wrappers.
//!
//! WordPress 6.8 stores options, usermeta, and postmeta with PHP's serializer
//! (`wp-includes/functions.php`: `maybe_serialize`, `maybe_unserialize`,
//! `is_serialized`). Strings are byte strings: the length prefix is a byte
//! count, so non-UTF-8 payloads round-trip.
//!
//! Objects are data only. The class name and properties are kept and nothing
//! is constructed. PHP references (`r` / `R`), custom `Serializable` payloads
//! (`C`), and enums (`E`) are rejected by [`unserialize`] — see
//! `reference/spec/QUESTIONS.md`.

/// Deepest array/object nesting [`unserialize`] will walk.
///
/// WordPress options and usermeta sit well under this. Deeper input returns
/// [`PhpError::DepthExceeded`] instead of overflowing the stack.
const MAX_DEPTH: usize = 128;

/// A PHP value as produced by `serialize` / `unserialize`.
///
/// Array order is the serialized order. Integer keys and string keys are
/// distinct. A canonical numeric string used as an array key (`"0"`, `"1"`,
/// `"-1"`, not `"00"`, `"-0"`, or `"+1"`) becomes an integer key, matching PHP.
#[derive(Debug, Clone, PartialEq)]
pub enum PhpValue {
    Null,
    Bool(bool),
    Int(i64),
    /// IEEE value. `NaN` compares unequal to itself, as in PHP.
    Float(f64),
    /// Raw bytes. The PHP length is the byte length, not a character count.
    String(Vec<u8>),
    /// Ordered map of integer and string keys.
    Array(Vec<(PhpKey, PhpValue)>),
    /// Serialized object. Never instantiated.
    Object {
        class_name: Vec<u8>,
        properties: Vec<(PhpKey, PhpValue)>,
    },
}

/// Key of a PHP array or object property, in serialized form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhpKey {
    Int(i64),
    String(Vec<u8>),
}

/// Failure while reading a PHP serialized payload.
///
/// Malformed input returns one of these. It does not panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhpError {
    /// The input ended before the value was complete.
    Truncated,
    /// A byte was not the one the format requires.
    Unexpected,
    /// A number, length, or boolean was not a legal PHP token.
    InvalidValue,
    /// Bytes remain after one complete value.
    TrailingData,
    /// `E`, `C`, `R`, or `r`: recognised by PHP, not represented here.
    Unsupported(u8),
    /// More than [`MAX_DEPTH`] nested arrays or objects.
    DepthExceeded,
}

impl std::fmt::Display for PhpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PhpError::Truncated => formatter.write_str("PHP serialized value is truncated"),
            PhpError::Unexpected => {
                formatter.write_str("PHP serialized value has an unexpected byte")
            }
            PhpError::InvalidValue => formatter.write_str("PHP serialized value is invalid"),
            PhpError::TrailingData => {
                formatter.write_str("PHP serialized value has trailing bytes")
            }
            PhpError::Unsupported(tag) => {
                if tag.is_ascii() {
                    write!(
                        formatter,
                        "PHP serialized type '{}' is not represented",
                        *tag as char
                    )
                } else {
                    write!(formatter, "PHP serialized type {tag:#x} is not represented")
                }
            }
            PhpError::DepthExceeded => {
                formatter.write_str("PHP serialized value is nested too deeply")
            }
        }
    }
}

impl std::error::Error for PhpError {}

/// Result of WordPress `maybe_serialize()`.
///
/// Arrays and objects are always serialized. A string that
/// [`is_serialized_strict`] accepts with `strict = false` is serialized again
/// (double serialization, WordPress ticket 12930). Null, bools, ints, floats,
/// and plain strings are returned unchanged — WordPress does not turn those
/// into `N;` / `b:1;` / `i:1;` here.
#[derive(Debug, Clone, PartialEq)]
pub enum MaybeSerialized<'a> {
    /// The value WordPress would store without calling `serialize`.
    Value(&'a PhpValue),
    /// Output of PHP `serialize`.
    Serialized(Vec<u8>),
}

/// WordPress `is_serialized($data)` with the default strict end check.
#[must_use]
pub fn is_serialized(data: &[u8]) -> bool {
    is_serialized_strict(data, true)
}

/// WordPress `is_serialized($data, $strict)`.
///
/// `strict` requires the trimmed string to end in `;` or `}`. `maybe_serialize`
/// passes `false`, which allows trailing bytes after a recognised prefix.
/// Non-string PHP values are outside this API: WordPress returns false for
/// them because serialized data is always a string, and callers pass bytes.
#[must_use]
pub fn is_serialized_strict(data: &[u8], strict: bool) -> bool {
    serialized_bytes(trim_php(data), strict)
}

/// PHP `unserialize`. Does not trim. Trailing bytes are an error.
///
/// [`maybe_unserialize`] follows WordPress: a complete value is kept when
/// extra bytes follow it. This function reports [`PhpError::TrailingData`].
///
/// Out-of-range `i:` tokens saturate to `i64::MIN` or `i64::MAX`, matching
/// PHP 8 on WordPress 6.8 (it warns and clamps; it does not return false).
pub fn unserialize(input: &[u8]) -> Result<PhpValue, PhpError> {
    let mut parser = Parser::new(input);
    let value = parser.parse_value(0)?;
    if parser.pos != parser.input.len() {
        return Err(PhpError::TrailingData);
    }
    Ok(value)
}

/// PHP `serialize`. Byte length prefixes, so non-UTF-8 strings round-trip.
#[must_use]
pub fn serialize(value: &PhpValue) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, value);
    out
}

/// WordPress `maybe_unserialize`.
///
/// When [`is_serialized`] is true the trimmed bytes are unserialized. PHP
/// keeps that value when more bytes follow it (`Extra data starting at
/// offset …` is a warning, and `@unserialize` hides it). A failed parse
/// (`b:2;`, a length mismatch, an unknown enum, …) becomes boolean `false`.
/// Otherwise the original bytes are returned as a string, without trimming.
#[must_use]
pub fn maybe_unserialize(data: &[u8]) -> PhpValue {
    if is_serialized(data) {
        let mut parser = Parser::new(trim_php(data));
        parser.parse_value(0).unwrap_or(PhpValue::Bool(false))
    } else {
        PhpValue::String(data.to_vec())
    }
}

/// WordPress `maybe_serialize`. See [`MaybeSerialized`].
#[must_use]
pub fn maybe_serialize(value: &PhpValue) -> MaybeSerialized<'_> {
    match value {
        PhpValue::Array(_) | PhpValue::Object { .. } => {
            MaybeSerialized::Serialized(serialize(value))
        }
        PhpValue::String(bytes) if is_serialized_strict(bytes, false) => {
            MaybeSerialized::Serialized(serialize(value))
        }
        _ => MaybeSerialized::Value(value),
    }
}

/// PHP `trim` default mask: space, tab, LF, VT, CR, NUL. Form feed is kept.
fn trim_php(data: &[u8]) -> &[u8] {
    let is_trimmed = |byte: u8| matches!(byte, 0x00 | b'\t' | b'\n' | 0x0b | b'\r' | b' ');
    let start = data
        .iter()
        .position(|byte| !is_trimmed(*byte))
        .unwrap_or(data.len());
    let end = data
        .iter()
        .rposition(|byte| !is_trimmed(*byte))
        .map_or(start, |index| index + 1);
    &data[start..end]
}

fn serialized_bytes(data: &[u8], strict: bool) -> bool {
    if data == b"N;" {
        return true;
    }
    if data.len() < 4 || data[1] != b':' {
        return false;
    }
    if strict {
        match data.last() {
            Some(b';' | b'}') => {}
            _ => return false,
        }
    } else {
        let semicolon = data.iter().position(|byte| *byte == b';');
        let brace = data.iter().position(|byte| *byte == b'}');
        if semicolon.is_none() && brace.is_none() {
            return false;
        }
        if semicolon.is_some_and(|index| index < 3) {
            return false;
        }
        if brace.is_some_and(|index| index < 4) {
            return false;
        }
    }
    match data[0] {
        b's' => {
            let quote_ok = if strict {
                data.get(data.len() - 2) == Some(&b'"')
            } else {
                data.contains(&b'"')
            };
            quote_ok && starts_with_counted_prefix(data, b's')
        }
        b'a' | b'O' | b'E' => starts_with_counted_prefix(data, data[0]),
        b'b' | b'i' | b'd' => matches_number_token(data, data[0], strict),
        _ => false,
    }
}

fn starts_with_counted_prefix(data: &[u8], token: u8) -> bool {
    let Some(rest) = data.strip_prefix(&[token, b':']) else {
        return false;
    };
    let mut digits = 0usize;
    for byte in rest {
        if byte.is_ascii_digit() {
            digits += 1;
        } else {
            return *byte == b':' && digits > 0;
        }
    }
    false
}

fn matches_number_token(data: &[u8], token: u8, strict: bool) -> bool {
    let Some(rest) = data.strip_prefix(&[token, b':']) else {
        return false;
    };
    let mut saw_number = false;
    for (index, byte) in rest.iter().enumerate() {
        if is_php_number_byte(*byte) {
            saw_number = true;
            continue;
        }
        if *byte == b';' && saw_number {
            return !strict || index + 1 == rest.len();
        }
        return false;
    }
    false
}

fn is_php_number_byte(byte: u8) -> bool {
    byte.is_ascii_digit() || matches!(byte, b'.' | b'E' | b'+' | b'-')
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0 }
    }

    fn peek(&self) -> Result<u8, PhpError> {
        self.input.get(self.pos).copied().ok_or(PhpError::Truncated)
    }

    fn bump(&mut self) -> Result<u8, PhpError> {
        let byte = self.peek()?;
        self.pos += 1;
        Ok(byte)
    }

    fn expect(&mut self, expected: u8) -> Result<(), PhpError> {
        if self.bump()? == expected {
            Ok(())
        } else {
            Err(PhpError::Unexpected)
        }
    }

    fn parse_usize(&mut self) -> Result<usize, PhpError> {
        let start = self.pos;
        if !self.peek()?.is_ascii_digit() {
            return Err(PhpError::InvalidValue);
        }
        while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        let digits = &self.input[start..self.pos];
        let text = std::str::from_utf8(digits).map_err(|_| PhpError::InvalidValue)?;
        text.parse::<usize>().map_err(|_| PhpError::InvalidValue)
    }

    fn read_until(&mut self, delimiter: u8) -> Result<&'a [u8], PhpError> {
        let start = self.pos;
        while self.pos < self.input.len() && self.input[self.pos] != delimiter {
            self.pos += 1;
        }
        if self.pos >= self.input.len() {
            return Err(PhpError::Truncated);
        }
        Ok(&self.input[start..self.pos])
    }

    fn parse_quoted_bytes(&mut self) -> Result<Vec<u8>, PhpError> {
        self.expect(b':')?;
        let len = self.parse_usize()?;
        self.expect(b':')?;
        self.expect(b'"')?;
        let available = self.input.len().saturating_sub(self.pos);
        if len > available {
            return Err(PhpError::Truncated);
        }
        let start = self.pos;
        self.pos += len;
        let bytes = self.input[start..self.pos].to_vec();
        self.expect(b'"')?;
        Ok(bytes)
    }

    fn parse_value(&mut self, depth: usize) -> Result<PhpValue, PhpError> {
        if depth > MAX_DEPTH {
            return Err(PhpError::DepthExceeded);
        }
        match self.bump()? {
            b'N' => {
                self.expect(b';')?;
                Ok(PhpValue::Null)
            }
            b'b' => self.parse_bool(),
            b'i' => self.parse_int_value(),
            b'd' => self.parse_float_value(),
            b's' => {
                let bytes = self.parse_quoted_bytes()?;
                self.expect(b';')?;
                Ok(PhpValue::String(bytes))
            }
            b'a' => self.parse_collection(depth, true),
            b'O' => self.parse_collection(depth, false),
            other @ (b'E' | b'C' | b'R' | b'r') => Err(PhpError::Unsupported(other)),
            _ => Err(PhpError::InvalidValue),
        }
    }

    fn parse_bool(&mut self) -> Result<PhpValue, PhpError> {
        self.expect(b':')?;
        let token = self.read_until(b';')?;
        self.expect(b';')?;
        match token {
            b"0" => Ok(PhpValue::Bool(false)),
            b"1" => Ok(PhpValue::Bool(true)),
            _ => Err(PhpError::InvalidValue),
        }
    }

    fn parse_int_value(&mut self) -> Result<PhpValue, PhpError> {
        self.expect(b':')?;
        let token = self.read_until(b';')?;
        self.expect(b';')?;
        Ok(PhpValue::Int(parse_php_int(token)?))
    }

    fn parse_float_value(&mut self) -> Result<PhpValue, PhpError> {
        self.expect(b':')?;
        let token = self.read_until(b';')?;
        self.expect(b';')?;
        Ok(PhpValue::Float(parse_php_float(token)?))
    }

    fn parse_collection(&mut self, depth: usize, array: bool) -> Result<PhpValue, PhpError> {
        let class_name = if array {
            None
        } else {
            Some(self.parse_quoted_bytes()?)
        };
        self.expect(b':')?;
        let count = self.parse_usize()?;
        self.expect(b':')?;
        self.expect(b'{')?;
        let mut entries = Vec::new();
        for _ in 0..count {
            let key = self.parse_key(array)?;
            let value = self.parse_value(depth + 1)?;
            upsert(&mut entries, key, value);
        }
        self.expect(b'}')?;
        if let Some(class_name) = class_name {
            Ok(PhpValue::Object {
                class_name,
                properties: entries,
            })
        } else {
            Ok(PhpValue::Array(entries))
        }
    }

    fn parse_key(&mut self, array: bool) -> Result<PhpKey, PhpError> {
        match self.bump()? {
            b'i' => {
                self.expect(b':')?;
                let token = self.read_until(b';')?;
                self.expect(b';')?;
                let number = parse_php_int(token)?;
                if array {
                    Ok(PhpKey::Int(number))
                } else {
                    // PHP: "object properties should include no integers".
                    Ok(PhpKey::String(number.to_string().into_bytes()))
                }
            }
            b's' => {
                let bytes = self.parse_quoted_bytes()?;
                self.expect(b';')?;
                if array {
                    Ok(canonical_array_key(bytes))
                } else {
                    Ok(PhpKey::String(bytes))
                }
            }
            _ => Err(PhpError::InvalidValue),
        }
    }
}

fn upsert(entries: &mut Vec<(PhpKey, PhpValue)>, key: PhpKey, value: PhpValue) {
    if let Some((_, slot)) = entries.iter_mut().find(|(existing, _)| existing == &key) {
        *slot = value;
    } else {
        entries.push((key, value));
    }
}

fn parse_php_int(token: &[u8]) -> Result<i64, PhpError> {
    if token.is_empty() {
        return Err(PhpError::InvalidValue);
    }
    let (negative, digits) = match token[0] {
        b'+' => (false, &token[1..]),
        b'-' => (true, &token[1..]),
        b'0'..=b'9' => (false, token),
        _ => return Err(PhpError::InvalidValue),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(PhpError::InvalidValue);
    }
    let text = std::str::from_utf8(digits).map_err(|_| PhpError::InvalidValue)?;
    match text.parse::<i64>() {
        Ok(magnitude) => {
            if negative {
                Ok(magnitude.checked_neg().unwrap_or(i64::MIN))
            } else {
                Ok(magnitude)
            }
        }
        Err(_) => Ok(if negative { i64::MIN } else { i64::MAX }),
    }
}

fn parse_php_float(token: &[u8]) -> Result<f64, PhpError> {
    // PHP's grammar is `"NAN" | "-"? "INF"`, then `iv | nv | nvexp`.
    // Rust's `f64` parser also accepts `inf`, `nan`, `infinity`, and `+INF`.
    if token == b"NAN" {
        return Ok(f64::NAN);
    }
    if token == b"INF" {
        return Ok(f64::INFINITY);
    }
    if token == b"-INF" {
        return Ok(f64::NEG_INFINITY);
    }
    if !is_php_float_literal(token) {
        return Err(PhpError::InvalidValue);
    }
    let text = std::str::from_utf8(token).map_err(|_| PhpError::InvalidValue)?;
    let number = text.parse::<f64>().map_err(|_| PhpError::InvalidValue)?;
    // zend_strtod keeps a minus sign on zero (`d:-0;`, `d:-0.00;`, `d:-0e0;`).
    if number == 0.0 && token.first() == Some(&b'-') {
        Ok(-0.0)
    } else {
        Ok(number)
    }
}

/// PHP `iv | nv | nvexp` from `var_unserializer.re` (PHP 8.3).
fn is_php_float_literal(token: &[u8]) -> bool {
    let Some(after_magnitude) = split_iv_or_nv(token) else {
        return false;
    };
    if after_magnitude.is_empty() {
        return true;
    }
    let Some(exponent) = after_magnitude
        .strip_prefix(b"e")
        .or_else(|| after_magnitude.strip_prefix(b"E"))
    else {
        return false;
    };
    split_iv(exponent).is_some_and(|rest| rest.is_empty())
}

fn split_iv_or_nv(token: &[u8]) -> Option<&[u8]> {
    let rest = match token.first() {
        Some(b'+' | b'-') => &token[1..],
        _ => token,
    };
    let mut index = 0;
    while rest.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if rest.get(index) == Some(&b'.') {
        let mut fraction = index + 1;
        while rest.get(fraction).is_some_and(u8::is_ascii_digit) {
            fraction += 1;
        }
        if index == 0 && fraction == index + 1 {
            return None;
        }
        return Some(&rest[fraction..]);
    }
    if index == 0 {
        return None;
    }
    Some(&rest[index..])
}

fn split_iv(token: &[u8]) -> Option<&[u8]> {
    let rest = match token.first() {
        Some(b'+' | b'-') => &token[1..],
        _ => token,
    };
    let mut index = 0;
    while rest.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == 0 {
        None
    } else {
        Some(&rest[index..])
    }
}

/// PHP casts a canonical integer string to an array index. `"00"`, `"-0"`,
/// and `"+1"` stay strings. Overflow stays a string, except `i64::MIN`, whose
/// positive magnitude does not fit in `i64` but is a real PHP index.
fn canonical_array_key(bytes: Vec<u8>) -> PhpKey {
    match canonical_index(&bytes) {
        Some(index) => PhpKey::Int(index),
        None => PhpKey::String(bytes),
    }
}

fn canonical_index(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let (negative, digits) = if bytes[0] == b'-' {
        (true, &bytes[1..])
    } else {
        (false, bytes)
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if digits[0] == b'0' {
        if negative || digits.len() != 1 {
            return None;
        }
        return Some(0);
    }
    if negative && digits == b"9223372036854775808" {
        return Some(i64::MIN);
    }
    let text = std::str::from_utf8(digits).ok()?;
    let magnitude: i64 = text.parse().ok()?;
    if negative {
        magnitude.checked_neg()
    } else {
        Some(magnitude)
    }
}

fn write_value(out: &mut Vec<u8>, value: &PhpValue) {
    match value {
        PhpValue::Null => out.extend_from_slice(b"N;"),
        PhpValue::Bool(true) => out.extend_from_slice(b"b:1;"),
        PhpValue::Bool(false) => out.extend_from_slice(b"b:0;"),
        PhpValue::Int(number) => {
            out.extend_from_slice(b"i:");
            out.extend_from_slice(number.to_string().as_bytes());
            out.push(b';');
        }
        PhpValue::Float(number) => {
            out.extend_from_slice(b"d:");
            out.extend_from_slice(format_php_f64(*number).as_bytes());
            out.push(b';');
        }
        PhpValue::String(bytes) => write_string(out, bytes),
        PhpValue::Array(entries) => {
            out.extend_from_slice(b"a:");
            push_usize(out, entries.len());
            out.extend_from_slice(b":{");
            for (key, child) in entries {
                write_key(out, key);
                write_value(out, child);
            }
            out.push(b'}');
        }
        PhpValue::Object {
            class_name,
            properties,
        } => {
            out.push(b'O');
            write_quoted(out, class_name);
            out.push(b':');
            push_usize(out, properties.len());
            out.extend_from_slice(b":{");
            for (key, child) in properties {
                write_key(out, key);
                write_value(out, child);
            }
            out.push(b'}');
        }
    }
}

fn write_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b's');
    write_quoted(out, bytes);
    out.push(b';');
}

fn write_quoted(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b':');
    push_usize(out, bytes.len());
    out.extend_from_slice(b":\"");
    out.extend_from_slice(bytes);
    out.push(b'"');
}

fn write_key(out: &mut Vec<u8>, key: &PhpKey) {
    match key {
        PhpKey::Int(number) => {
            out.extend_from_slice(b"i:");
            out.extend_from_slice(number.to_string().as_bytes());
            out.push(b';');
        }
        PhpKey::String(bytes) => write_string(out, bytes),
    }
}

fn push_usize(out: &mut Vec<u8>, number: usize) {
    out.extend_from_slice(number.to_string().as_bytes());
}

fn format_php_f64(value: f64) -> String {
    if value.is_nan() {
        return "NAN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-INF".to_owned()
        } else {
            "INF".to_owned()
        };
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }
    // Exact integers inside the f64 mantissa match PHP's `d:1;` form.
    if value.fract() == 0.0 && value.abs() < (1_u64 << 53) as f64 {
        #[allow(clippy::cast_possible_truncation)]
        let as_int = value as i64;
        return as_int.to_string();
    }
    let mut rendered = value.to_string();
    if let Some(index) = rendered.find('e') {
        rendered.replace_range(index..index + 1, "E");
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_round_trip(value: &PhpValue) {
        let encoded = serialize(value);
        assert!(
            is_serialized(&encoded),
            "not recognised as serialized: {}",
            String::from_utf8_lossy(&encoded)
        );
        assert_eq!(unserialize(&encoded).as_ref(), Ok(value));
    }

    fn string_key(text: &str) -> PhpKey {
        PhpKey::String(text.as_bytes().to_vec())
    }

    fn php_string(text: &str) -> PhpValue {
        PhpValue::String(text.as_bytes().to_vec())
    }

    #[test]
    fn round_trips_every_scalar_and_nested_values() {
        let samples = [
            PhpValue::Null,
            PhpValue::Bool(true),
            PhpValue::Bool(false),
            PhpValue::Int(0),
            PhpValue::Int(1),
            PhpValue::Int(-1),
            PhpValue::Int(i64::MAX),
            PhpValue::Int(i64::MIN),
            PhpValue::Float(0.0),
            PhpValue::Float(1.0),
            PhpValue::Float(1.1),
            PhpValue::Float(0.1),
            PhpValue::Float(1.23e-5),
            PhpValue::Float(1.23e50),
            PhpValue::Float(f64::MAX),
            PhpValue::String(Vec::new()),
            php_string("hello"),
            php_string("a\nb"),
            php_string("日本語"),
            php_string("é"),
            php_string("quote\"inside"),
            PhpValue::String(vec![0xff, 0x00, 0xfe]),
            PhpValue::String(b"\0*\0protected".to_vec()),
            PhpValue::Array(vec![]),
            PhpValue::Array(vec![
                (PhpKey::Int(0), PhpValue::Int(1)),
                (PhpKey::Int(1), PhpValue::Int(1)),
                (PhpKey::Int(2), PhpValue::Int(2)),
                (PhpKey::Int(3), PhpValue::Int(3)),
                (PhpKey::Int(4), PhpValue::Int(5)),
                (PhpKey::Int(5), PhpValue::Int(8)),
                (PhpKey::Int(6), PhpValue::Int(13)),
            ]),
            PhpValue::Array(vec![
                (string_key("b"), PhpValue::Int(1)),
                (string_key("a"), PhpValue::Int(2)),
                (PhpKey::Int(0), php_string("nested-sibling")),
            ]),
            PhpValue::Array(vec![(
                PhpKey::Int(0),
                PhpValue::Array(vec![(string_key("k"), php_string("v"))]),
            )]),
            PhpValue::Object {
                class_name: b"stdClass".to_vec(),
                properties: vec![],
            },
            PhpValue::Object {
                class_name: b"stdClass".to_vec(),
                properties: vec![
                    (string_key("test"), PhpValue::Bool(true)),
                    (string_key("0"), php_string("1")),
                    (string_key("1"), PhpValue::Int(2)),
                ],
            },
            PhpValue::Object {
                class_name: vec![0xff, b'A'],
                properties: vec![(PhpKey::String(vec![0xff]), PhpValue::Null)],
            },
        ];
        for sample in &samples {
            assert_round_trip(sample);
        }
    }

    #[test]
    fn float_specials_match_php_tokens() {
        assert_eq!(serialize(&PhpValue::Float(-0.0)), b"d:-0;");
        assert_eq!(serialize(&PhpValue::Float(f64::INFINITY)), b"d:INF;");
        assert_eq!(serialize(&PhpValue::Float(f64::NEG_INFINITY)), b"d:-INF;");
        assert_eq!(serialize(&PhpValue::Float(f64::NAN)), b"d:NAN;");

        match unserialize(b"d:-0;").unwrap() {
            PhpValue::Float(number) => {
                assert!(number == 0.0 && number.is_sign_negative());
            }
            other => panic!("expected -0, got {other:?}"),
        }
        match unserialize(b"d:NAN;").unwrap() {
            PhpValue::Float(number) => assert!(number.is_nan()),
            other => panic!("expected NAN, got {other:?}"),
        }
        assert_eq!(
            unserialize(b"d:INF;").unwrap(),
            PhpValue::Float(f64::INFINITY)
        );
        assert_eq!(
            unserialize(b"d:-INF;").unwrap(),
            PhpValue::Float(f64::NEG_INFINITY)
        );
        // WordPress's detector does not treat INF/NAN as serialized.
        assert!(!is_serialized(b"d:NAN;"));
        assert!(!is_serialized(b"d:INF;"));
        assert!(!is_serialized(b"d:-INF;"));
        assert_eq!(
            maybe_unserialize(b"d:NAN;"),
            PhpValue::String(b"d:NAN;".to_vec())
        );

        let large = unserialize(b"d:1.7976931348623157E+308;").unwrap();
        assert_eq!(large, PhpValue::Float(f64::MAX));
        assert!(is_serialized(b"d:1.7976931348623157E+308;"));
        match unserialize(b"d:-0.00;").unwrap() {
            PhpValue::Float(number) => {
                assert!(number == 0.0 && number.is_sign_negative());
            }
            other => panic!("expected -0, got {other:?}"),
        }
        assert_eq!(unserialize(b"d:1.;").unwrap(), PhpValue::Float(1.0));
        assert_eq!(unserialize(b"d:.5;").unwrap(), PhpValue::Float(0.5));
        assert_eq!(unserialize(b"d:1e2;").unwrap(), PhpValue::Float(100.0));
        // WordPress's detector allows `E` only. PHP `unserialize` allows `e`.
        assert!(!is_serialized(b"d:1e2;"));
        assert_eq!(
            maybe_unserialize(b"d:1e2;"),
            PhpValue::String(b"d:1e2;".to_vec())
        );
        assert!(is_serialized(b"d:1E2;"));
        assert_eq!(maybe_unserialize(b"d:1E2;"), PhpValue::Float(100.0));
        for rejected in [
            &b"d:+INF;"[..],
            b"d:inf;",
            b"d:nan;",
            b"d:infinity;",
            b"d:-nan;",
            b"d:1.2.3;",
        ] {
            assert!(
                unserialize(rejected).is_err(),
                "expected error for {}",
                String::from_utf8_lossy(rejected)
            );
        }
        assert!(is_serialized(
            b"a:2:{i:0;d:1.7976931348623157E+308;i:1;d:1.23E+50;}"
        ));
    }

    #[test]
    fn multibyte_utf8_uses_byte_length() {
        let encoded = serialize(&php_string("日本語"));
        assert_eq!(encoded, "s:9:\"日本語\";".as_bytes());
        assert_round_trip(&php_string("café"));
    }

    #[test]
    fn parses_administrator_capability_and_user_roles_fixture() {
        let caps = unserialize(b"a:1:{s:13:\"administrator\";b:1;}").unwrap();
        assert_eq!(
            caps,
            PhpValue::Array(vec![(string_key("administrator"), PhpValue::Bool(true))])
        );
        assert_eq!(serialize(&caps), b"a:1:{s:13:\"administrator\";b:1;}");

        let sql = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/wp-6.8/sample.sql"
        ))
        .expect("fixture sample.sql");
        let roles_raw = sql_php_string(&sql, "'wp_user_roles','");
        let roles = unserialize(&roles_raw).unwrap();
        assert_eq!(serialize(&roles), roles_raw);

        let PhpValue::Array(entries) = &roles else {
            panic!("wp_user_roles is an array");
        };
        assert_eq!(
            entries
                .iter()
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>(),
            vec![
                string_key("administrator"),
                string_key("editor"),
                string_key("author"),
                string_key("contributor"),
                string_key("subscriber"),
            ]
        );
        let admin = expect_entry(entries, "administrator");
        let PhpValue::Array(fields) = admin else {
            panic!("role is an array");
        };
        assert_eq!(expect_entry(fields, "name"), &php_string("Administrator"));
        let PhpValue::Array(capabilities) = expect_entry(fields, "capabilities") else {
            panic!("capabilities is an array");
        };
        assert_eq!(capabilities.len(), 61);
        assert_eq!(
            expect_entry(capabilities, "switch_themes"),
            &PhpValue::Bool(true)
        );
        assert_eq!(
            expect_entry(capabilities, "manage_options"),
            &PhpValue::Bool(true)
        );
        assert_eq!(expect_entry(capabilities, "level_0"), &PhpValue::Bool(true));

        let subscriber = expect_entry(entries, "subscriber");
        let PhpValue::Array(fields) = subscriber else {
            panic!("subscriber is an array");
        };
        let PhpValue::Array(capabilities) = expect_entry(fields, "capabilities") else {
            panic!("subscriber capabilities");
        };
        assert_eq!(capabilities.len(), 2);
        assert_eq!(expect_entry(capabilities, "read"), &PhpValue::Bool(true));

        let passwords = sql_php_string(&sql, "'_application_passwords','");
        let parsed = unserialize(&passwords).unwrap();
        assert_eq!(serialize(&parsed), passwords);
        let PhpValue::Array(items) = &parsed else {
            panic!("application passwords");
        };
        let PhpValue::Array(fields) = &items[0].1 else {
            panic!("password record");
        };
        assert_eq!(
            expect_entry(fields, "uuid"),
            &php_string("00000000-0000-4000-8000-000000000001")
        );
        assert_eq!(expect_entry(fields, "name"), &php_string("fixture"));
        assert_eq!(
            expect_entry(fields, "created"),
            &PhpValue::Int(1_705_312_800)
        );
        assert_eq!(expect_entry(fields, "last_used"), &PhpValue::Null);
        assert_eq!(expect_entry(fields, "last_ip"), &PhpValue::Null);
        assert_eq!(
            expect_entry(fields, "app_id"),
            &PhpValue::String(Vec::new())
        );
    }

    fn expect_entry<'a>(entries: &'a [(PhpKey, PhpValue)], key: &str) -> &'a PhpValue {
        entries
            .iter()
            .find(|(candidate, _)| candidate == &string_key(key))
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing key {key}"))
    }

    fn sql_php_string(sql: &str, needle: &str) -> Vec<u8> {
        let start = sql
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle}"));
        let rest = &sql[start + needle.len()..];
        // Option rows are `'value','autoload'`. Usermeta rows are `'value')`.
        let end = [rest.find("','"), rest.find("')")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or_else(|| panic!("missing terminator after {needle}"));
        rest[..end].replace("\\\"", "\"").into_bytes()
    }

    #[test]
    fn is_serialized_matches_wordpress_unit_tests() {
        // Ported from WordPress 6.8 `tests/phpunit/tests/functions/isSerialized.php`.
        // The data provider's "serialized integer 1" row calls `serialize(-1)`
        // (a copy-paste). `i:1;` is `serialize(1)`, which is what that name means.
        // Non-string rows (array, object, null, bool, int, float) are omitted:
        // WordPress returns false because those are not strings.
        let cases: &[(&str, &[u8], bool)] = &[
            ("serialized empty array", b"a:0:{}", true),
            (
                "serialized non-empty array",
                b"a:7:{i:0;i:1;i:1;i:1;i:2;i:2;i:3;i:3;i:4;i:5;i:5;i:8;i:6;i:13;}",
                true,
            ),
            ("serialized empty object", b"O:8:\"stdClass\":0:{}", true),
            (
                "serialized non-empty object",
                b"O:8:\"stdClass\":3:{s:4:\"test\";b:1;s:1:\"0\";s:1:\"1\";s:1:\"1\";i:2;}",
                true,
            ),
            ("serialized null", b"N;", true),
            ("serialized boolean true", b"b:1;", true),
            ("serialized boolean false", b"b:0;", true),
            ("serialized integer -1", b"i:-1;", true),
            ("serialized integer 1", b"i:1;", true),
            ("serialized float 1.1", b"d:1.1;", true),
            (
                "serialized string",
                b"s:30:\"this string will be serialized\";",
                true,
            ),
            ("serialized string with line break", b"s:3:\"a\nb\";", true),
            (
                "serialized string with leading and trailing spaces",
                b"   s:25:\"this string is serialized\";   ",
                true,
            ),
            ("serialized enum", b"E:7:\"Foo:bar\";", true),
            ("large float", b"d:1.7976931348623157E+308;", true),
            (
                "array of large floats",
                b"a:2:{i:0;d:1.7976931348623157E+308;i:1;d:1.23E+50;}",
                true,
            ),
            ("a string", b"a string", false),
            ("a string with line break", b"a\nb", false),
            (
                "a string with leading and trailing garbage",
                b"garbage:a:0:garbage;",
                false,
            ),
            ("a string with missing double quotes", b"s:4:test;", false),
            ("a string that is too short", b"s:3", false),
            ("not a colon in second position", b"s!3:\"foo\";", false),
            (
                "no trailing semicolon (strict check)",
                b"s:3:\"foo\"",
                false,
            ),
            (
                "custom serializable (ticket 17375)",
                b"C:16:\"Serialized_Class\":6:{a:0:{}}",
                false,
            ),
        ];
        assert!(cases.len() >= 20, "ported {} cases", cases.len());
        for (name, data, expected) in cases {
            assert_eq!(
                is_serialized(data),
                *expected,
                "{name}: {}",
                String::from_utf8_lossy(data)
            );
        }
    }

    #[test]
    fn is_serialized_strict_flag_and_trim_match_wordpress() {
        assert!(is_serialized(b"\0\x0b b:1;\t\n\r "));
        assert!(!is_serialized(b"\x0cb:1;"));
        assert!(is_serialized(b"  N;  "));
        assert!(!is_serialized(b"N;x"));

        let loose_true = [
            b"b:1;trailing".as_slice(),
            b"a:0:{}trailing",
            b"s:3:\"foo\";extra",
        ];
        for data in loose_true {
            assert!(!is_serialized(data), "{}", String::from_utf8_lossy(data));
            assert!(
                is_serialized_strict(data, false),
                "{}",
                String::from_utf8_lossy(data)
            );
        }
        assert!(!is_serialized(b"s:3:\"foo\""));
        assert!(!is_serialized_strict(b"s:3:\"foo\"", false));
        assert!(!is_serialized(b"R:1;"));
        assert!(!is_serialized(b"r:1;"));
    }

    #[test]
    fn maybe_serialize_and_maybe_unserialize_follow_wordpress() {
        assert_eq!(
            maybe_serialize(&php_string("a string")),
            MaybeSerialized::Value(&php_string("a string"))
        );
        assert_eq!(
            maybe_serialize(&PhpValue::Bool(true)),
            MaybeSerialized::Value(&PhpValue::Bool(true))
        );
        assert_eq!(
            maybe_serialize(&PhpValue::Int(1)),
            MaybeSerialized::Value(&PhpValue::Int(1))
        );
        assert_eq!(
            maybe_serialize(&PhpValue::Null),
            MaybeSerialized::Value(&PhpValue::Null)
        );
        assert_eq!(
            maybe_serialize(&PhpValue::Float(1.1)),
            MaybeSerialized::Value(&PhpValue::Float(1.1))
        );

        let empty = PhpValue::Array(vec![]);
        assert_eq!(
            maybe_serialize(&empty),
            MaybeSerialized::Serialized(b"a:0:{}".to_vec())
        );
        assert_eq!(
            maybe_serialize(&php_string("a:0:{}")),
            MaybeSerialized::Serialized(b"s:6:\"a:0:{}\";".to_vec())
        );
        assert_eq!(
            maybe_serialize(&php_string("b:1;junk")),
            MaybeSerialized::Serialized(b"s:8:\"b:1;junk\";".to_vec())
        );

        let padded = b"   s:25:\"this string is serialized\";   ";
        assert_eq!(
            maybe_unserialize(padded),
            php_string("this string is serialized")
        );
        match maybe_serialize(&PhpValue::String(padded.to_vec())) {
            MaybeSerialized::Serialized(encoded) => {
                assert_eq!(
                    unserialize(&encoded).unwrap(),
                    PhpValue::String(padded.to_vec())
                );
            }
            MaybeSerialized::Value(value) => panic!("expected double serialize, got {value:?}"),
        }

        assert_eq!(maybe_unserialize(b"hello"), php_string("hello"));
        assert_eq!(maybe_unserialize(b"  hello  "), php_string("  hello  "));
        assert_eq!(maybe_unserialize(b"b:1;"), PhpValue::Bool(true));
        assert_eq!(maybe_unserialize(b"  b:0;  "), PhpValue::Bool(false));
        assert_eq!(maybe_unserialize(b"N;"), PhpValue::Null);
        assert_eq!(maybe_unserialize(b"s:3:\"foo\""), php_string("s:3:\"foo\""));
        // Passes the detector, fails PHP unserialize → false.
        assert!(is_serialized(b"b:2;"));
        assert_eq!(maybe_unserialize(b"b:2;"), PhpValue::Bool(false));
        assert_eq!(maybe_unserialize(b"s:3:\"ab\";"), PhpValue::Bool(false));
        assert_eq!(
            maybe_unserialize(b"E:7:\"Foo:bar\";"),
            PhpValue::Bool(false)
        );
        // Strict `is_serialized` is true and PHP warns about extra data, but
        // `@unserialize` still returns the value.
        assert_eq!(maybe_unserialize(b"a:0:{}}"), PhpValue::Array(vec![]));
        assert_eq!(maybe_unserialize(b"s:1:\"a\";s:1:\"b\";"), php_string("a"));
        assert_eq!(
            maybe_unserialize(b"O:8:\"stdClass\":0:{}}"),
            PhpValue::Object {
                class_name: b"stdClass".to_vec(),
                properties: vec![],
            }
        );
        assert_eq!(unserialize(b"a:0:{}}"), Err(PhpError::TrailingData));
        // The strict detector rejects this, so the original bytes are kept.
        assert_eq!(maybe_unserialize(b"b:1;}"), php_string("b:1;}"));
    }

    #[test]
    fn php_array_key_and_integer_rules() {
        assert_eq!(
            serialize(&unserialize(b"a:1:{s:1:\"0\";i:5;}").unwrap()),
            b"a:1:{i:0;i:5;}"
        );
        assert_eq!(
            serialize(&unserialize(b"a:1:{s:2:\"00\";i:6;}").unwrap()),
            b"a:1:{s:2:\"00\";i:6;}"
        );
        assert_eq!(
            serialize(&unserialize(b"a:1:{s:2:\"-1\";i:7;}").unwrap()),
            b"a:1:{i:-1;i:7;}"
        );
        assert_eq!(
            serialize(&unserialize(b"a:1:{s:2:\"-0\";i:1;}").unwrap()),
            b"a:1:{s:2:\"-0\";i:1;}"
        );
        assert_eq!(
            serialize(&unserialize(b"a:1:{s:2:\"+1\";i:8;}").unwrap()),
            b"a:1:{s:2:\"+1\";i:8;}"
        );
        let object = b"O:8:\"stdClass\":1:{s:1:\"0\";i:5;}";
        assert_eq!(serialize(&unserialize(object).unwrap()), object);
        // PHP converts an integer property name to its decimal string.
        assert_eq!(
            serialize(&unserialize(b"O:8:\"stdClass\":1:{i:0;i:5;}").unwrap()),
            b"O:8:\"stdClass\":1:{s:1:\"0\";i:5;}"
        );
        assert_eq!(
            unserialize(b"O:8:\"stdClass\":2:{i:0;i:1;s:1:\"0\";i:9;}").unwrap(),
            PhpValue::Object {
                class_name: b"stdClass".to_vec(),
                properties: vec![(string_key("0"), PhpValue::Int(9))],
            }
        );
        assert_eq!(
            unserialize(b"O:8:\"stdClass\":1:{i:-0;N;}").unwrap(),
            PhpValue::Object {
                class_name: b"stdClass".to_vec(),
                properties: vec![(string_key("0"), PhpValue::Null)],
            }
        );

        assert_eq!(
            unserialize(b"a:2:{i:0;i:1;i:0;i:9;}").unwrap(),
            PhpValue::Array(vec![(PhpKey::Int(0), PhpValue::Int(9))])
        );
        assert_eq!(unserialize(b"i:+1;").unwrap(), PhpValue::Int(1));
        assert_eq!(unserialize(b"i:01;").unwrap(), PhpValue::Int(1));
        assert_eq!(unserialize(b"i:-0;").unwrap(), PhpValue::Int(0));
        assert_eq!(
            unserialize(b"i:9223372036854775808;").unwrap(),
            PhpValue::Int(i64::MAX)
        );
        assert_eq!(
            unserialize(b"i:-9223372036854775809;").unwrap(),
            PhpValue::Int(i64::MIN)
        );
        assert_eq!(
            unserialize(b"i:-9223372036854775808;").unwrap(),
            PhpValue::Int(i64::MIN)
        );
        let min_key = b"a:1:{s:20:\"-9223372036854775808\";i:1;}";
        assert_eq!(
            unserialize(min_key).unwrap(),
            PhpValue::Array(vec![(PhpKey::Int(i64::MIN), PhpValue::Int(1))])
        );
    }

    #[test]
    fn malformed_input_is_an_error() {
        let errors = [
            &b""[..],
            b"a:1:{",
            b"s:5:\"hi\";",
            b"b:2;",
            b"i:;",
            b"i:1.5;",
            b"O:2:\"abc\":0:{}",
            b"N",
            b"b:1;x",
            b"N;;",
        ];
        for input in errors {
            assert!(
                unserialize(input).is_err(),
                "expected error for {}",
                String::from_utf8_lossy(input)
            );
        }
        assert_eq!(
            unserialize(b"E:7:\"Foo:bar\";"),
            Err(PhpError::Unsupported(b'E'))
        );
        assert_eq!(
            unserialize(b"C:16:\"Serialized_Class\":6:{a:0:{}}"),
            Err(PhpError::Unsupported(b'C'))
        );
        assert_eq!(unserialize(b"b:1;x"), Err(PhpError::TrailingData));
    }

    #[test]
    fn deep_nesting_returns_an_error_without_panicking() {
        assert!(unserialize(&nested_arrays(MAX_DEPTH)).is_ok());
        assert_eq!(
            unserialize(&nested_arrays(MAX_DEPTH + 1)),
            Err(PhpError::DepthExceeded)
        );
    }

    fn nested_arrays(depth: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..depth {
            out.extend_from_slice(b"a:1:{i:0;");
        }
        out.extend_from_slice(b"i:1;");
        out.resize(out.len() + depth, b'}');
        out
    }

    #[test]
    fn random_byte_strings_do_not_panic() {
        let mut state = 0x1234_5678_9abc_def0_u64;
        for index in 0..10_000 {
            let mut length = (xorshift(&mut state) % 96) as usize;
            if index % 17 == 0 {
                length = 0;
            }
            let mut bytes = vec![0_u8; length];
            for byte in &mut bytes {
                *byte = (xorshift(&mut state) >> 33) as u8;
            }
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = is_serialized(&bytes);
                let _ = is_serialized_strict(&bytes, false);
                if let Ok(value) = unserialize(&bytes) {
                    let _ = maybe_serialize(&value);
                    let encoded = serialize(&value);
                    let again = unserialize(&encoded).unwrap_or_else(|error| {
                        panic!("reparse {error} of {bytes:?} -> {encoded:?}")
                    });
                    assert!(
                        same_value(&value, &again),
                        "round trip failed for {bytes:?}"
                    );
                }
                let _ = maybe_unserialize(&bytes);
                let _ = maybe_serialize(&PhpValue::String(bytes.clone()));
            }));
            if let Err(payload) = outcome {
                let message = panic_message(&payload);
                panic!("input {bytes:?} panicked: {message}");
            }
        }
    }

    fn same_value(left: &PhpValue, right: &PhpValue) -> bool {
        match (left, right) {
            (PhpValue::Float(left), PhpValue::Float(right)) => {
                (left.is_nan() && right.is_nan()) || left == right
            }
            (PhpValue::Array(left), PhpValue::Array(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| left.0 == right.0 && same_value(&left.1, &right.1))
            }
            (
                PhpValue::Object {
                    class_name: left_class,
                    properties: left_props,
                },
                PhpValue::Object {
                    class_name: right_class,
                    properties: right_props,
                },
            ) => {
                left_class == right_class
                    && left_props.len() == right_props.len()
                    && left_props
                        .iter()
                        .zip(right_props)
                        .all(|(left, right)| left.0 == right.0 && same_value(&left.1, &right.1))
            }
            _ => left == right,
        }
    }

    fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
        if let Some(message) = payload.downcast_ref::<&str>() {
            (*message).to_owned()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else {
            "non-string panic".to_owned()
        }
    }

    fn xorshift(state: &mut u64) -> u64 {
        let mut next = *state;
        next ^= next << 13;
        next ^= next >> 7;
        next ^= next << 17;
        *state = next;
        next
    }
}
