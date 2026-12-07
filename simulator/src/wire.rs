//! Independent instrument envelope and strict JSON decoder.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Map, Value};
use std::fmt;
pub const MAX_BODY: usize = 1_048_576;
pub const VERSION: &str = "m1-ultra-workflow-1";
pub const AUTO_ROUTE: &str = "/simulator/automatic-distance/v1";
pub const MARKING_ROUTE: &str = "/simulator/marking/v1";
pub const CIRCLE_ROUTE: &str = "/simulator/marking/v2";
pub fn crc(bytes: &[u8]) -> u16 {
    let mut value = 0_u16;
    for b in bytes {
        value ^= u16::from(*b);
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    value
}
pub fn encode(kind: u8, body: &[u8]) -> Result<Vec<u8>, String> {
    if body.len() > MAX_BODY {
        return Err("body limit".into());
    }
    let n = body.len();
    let mut out = vec![0xba, 0xbe, (n >> 16) as u8, (n >> 8) as u8, n as u8, kind];
    out.extend_from_slice(&if kind & 128 != 0 { 0 } else { crc(body) }.to_be_bytes());
    let h = crc(&out);
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}
pub fn decode(frame: &[u8]) -> Result<(u8, &[u8]), String> {
    if !(10..=MAX_BODY + 10).contains(&frame.len()) {
        return Err("binary limit".into());
    }
    if frame[..2] != [0xba, 0xbe]
        || ((usize::from(frame[2]) << 16) | (usize::from(frame[3]) << 8) | usize::from(frame[4]))
            != frame.len() - 10
    {
        return Err("magic or length".into());
    }
    if u16::from_be_bytes([frame[8], frame[9]]) != crc(&frame[..8]) {
        return Err("header CRC".into());
    }
    let kind = frame[5];
    let body = &frame[10..];
    if u16::from_be_bytes([frame[6], frame[7]]) != if kind & 128 != 0 { 0 } else { crc(body) } {
        return Err("body CRC".into());
    }
    Ok((kind, body))
}
pub fn packet(v: &Value) -> Result<Vec<u8>, String> {
    encode(4, &serde_json::to_vec(v).map_err(|e| e.to_string())?)
}
// RawValue lets domain guards refuse huge numeric literals without losing the
// correlated instruction stream. No custom JSON tokenizer or production codec.
struct RawFields(Vec<(String, Box<serde_json::value::RawValue>)>);
impl<'de> Deserialize<'de> for RawFields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = RawFields;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON object with unique keys")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                let mut keys = std::collections::HashSet::new();
                while let Some((key, value)) =
                    map.next_entry::<String, Box<serde_json::value::RawValue>>()?
                {
                    if !keys.insert(key.clone()) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    entries.push((key, value));
                }
                Ok(RawFields(entries))
            }
        }
        d.deserialize_map(Fields)
    }
}
fn raw_value(raw: &serde_json::value::RawValue, depth: usize) -> Result<Value, String> {
    if depth > 128 {
        return Err("JSON nesting limit".into());
    }
    let text = raw.get();
    match text.as_bytes().first() {
        Some(b'{') => {
            let RawFields(fields) = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut values = Map::new();
            for (k, v) in fields {
                values.insert(k, raw_value(&v, depth + 1)?);
            }
            Ok(Value::Object(values))
        }
        Some(b'[') => {
            let a: Vec<Box<serde_json::value::RawValue>> =
                serde_json::from_str(text).map_err(|e| e.to_string())?;
            a.into_iter()
                .map(|v| raw_value(&v, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        Some(b'-' | b'0'..=b'9') => Ok(serde_json::from_str(text)
            .unwrap_or_else(|_| serde_json::json!({"$simulator.unsupported_number":true}))),
        _ => serde_json::from_str(text).map_err(|e| e.to_string()),
    }
}
pub fn unsupported_number(v: &Value) -> bool {
    match v {
        Value::Object(o) => {
            o.contains_key("$simulator.unsupported_number") || o.values().any(unsupported_number)
        }
        Value::Array(a) => a.iter().any(unsupported_number),
        _ => false,
    }
}
pub fn parse(body: &[u8]) -> Result<Value, String> {
    if body.len() > MAX_BODY {
        return Err("JSON body limit".into());
    }
    let raw: Box<serde_json::value::RawValue> =
        serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let v = raw_value(&raw, 0)?;
    if !v.is_object() {
        return Err("JSON object required".into());
    }
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_nested_duplicate_and_invalid_json() {
        for b in [
            br#"{"a":{"x":1,"x":2}}"#.as_slice(),
            br#"{"a":NaN}"#,
            br#"{}{}"#,
            b"[]",
        ] {
            assert!(parse(b).is_err());
        }
    }
    #[test]
    fn oversized_numeric_literal_retains_correlation_for_domain_refusal() {
        let body = format!(
            r#"{{"transactionId":17,"data":{{"x":1{}}}}}"#,
            "0".repeat(400)
        );
        let request = parse(body.as_bytes()).unwrap();
        assert_eq!(request["transactionId"], 17);
        assert!(unsupported_number(&request));
        assert!(!unsupported_number(
            &parse(br#"{"transactionId":17,"x":300.0}"#).unwrap()
        ));
    }
    #[test]
    fn independent_envelope_roundtrip_and_corruption() {
        let b = encode(4, b"hello").unwrap();
        assert_eq!(decode(&b).unwrap(), (4, b"hello".as_slice()));
        for i in 0..b.len() {
            let mut c = b.clone();
            c[i] ^= 1;
            assert!(decode(&c).is_err());
        }
    }
}
