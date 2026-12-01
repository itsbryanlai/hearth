//! The shape of a raw agent event: field names and value types, never values.
//!
//! Encoding:
//! - string, number, bool, null become the strings `"string"`, `"number"`,
//!   `"bool"`, `"null"`;
//! - an array becomes `{"$array": <length>, "item": <shape of first element>}`
//!   (`item` is absent for an empty array);
//! - an object keeps plain identifier-like keys (at most 64 chars of
//!   `[A-Za-z0-9_-]`, starting with a letter, no run of 5 or more digits);
//!   any other key (a path, an id, a long name) is renamed `$key` (then
//!   `$key#2`, ...) so a value cannot leak through a key;
//! - depth is capped at 8 and an object keeps at most 64 keys; what is cut
//!   becomes `{"$truncated": true}`.

use serde_json::{Map, Value, json};

const MAX_DEPTH: usize = 8;
const MAX_KEYS: usize = 64;
const MAX_KEY_LEN: usize = 64;

pub fn raw_shape(value: &Value) -> Value {
    shape(value, 0)
}

fn shape(value: &Value, depth: usize) -> Value {
    match value {
        Value::Null => json!("null"),
        Value::Bool(_) => json!("bool"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
        Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => json!({"$truncated": true}),
        Value::Array(items) => {
            let mut out = Map::new();
            out.insert("$array".into(), json!(items.len()));
            if let Some(first) = items.first() {
                out.insert("item".into(), shape(first, depth + 1));
            }
            Value::Object(out)
        }
        Value::Object(map) => {
            let mut out = Map::new();
            let mut renamed = 0usize;
            for (k, v) in map.iter().take(MAX_KEYS) {
                let key = if plain_key(k) {
                    k.clone()
                } else {
                    renamed += 1;
                    if renamed == 1 {
                        "$key".to_owned()
                    } else {
                        format!("$key#{renamed}")
                    }
                };
                out.insert(key, shape(v, depth + 1));
            }
            if map.len() > MAX_KEYS {
                out.insert("$truncated".into(), json!(true));
            }
            Value::Object(out)
        }
    }
}

fn plain_key(k: &str) -> bool {
    if k.is_empty() || k.len() > MAX_KEY_LEN {
        return false;
    }
    if !k.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if !k
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return false;
    }
    let mut run = 0;
    for c in k.chars() {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 5 {
            return false;
        }
    }
    true
}

/// Rewrite every stored raw payload to its shape (migration 5). A payload
/// that is not valid JSON is dropped.
pub(super) fn rewrite_all(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare("SELECT id, raw_json FROM events WHERE raw_json IS NOT NULL")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut update = tx.prepare("UPDATE events SET raw_json = ?1 WHERE id = ?2")?;
    for (id, raw) in rows {
        let shaped = serde_json::from_str::<Value>(&raw)
            .ok()
            .map(|v| raw_shape(&v).to_string());
        update.execute(rusqlite::params![shaped, id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fails if any input value or path-like/id-like key survives in the shape.
    #[test]
    fn shape_keeps_names_and_types_never_values() {
        let deep = (0..12).fold(json!("deepsecret"), |acc, _| json!({"n": acc}));
        let wide: Map<String, Value> = (0..70)
            .map(|i| (format!("k{i}"), json!("widesecret")))
            .collect();
        let cases: Vec<(Value, Value, Vec<&str>)> = vec![
            (json!("topsecret"), json!("string"), vec!["topsecret"]),
            (json!(12345), json!("number"), vec!["12345"]),
            (
                json!({"a": true, "b": null, "c": "x-secret"}),
                json!({"a": "bool", "b": "null", "c": "string"}),
                vec!["x-secret"],
            ),
            (
                json!({"list": ["first-secret", "second-secret"]}),
                json!({"list": {"$array": 2, "item": "string"}}),
                vec!["secret"],
            ),
            (json!([]), json!({"$array": 0}), vec![]),
            (
                json!({"/Users/me/project/file.rs": "v", "tool": "w"}),
                json!({"$key": "string", "tool": "string"}),
                vec!["/Users", "file.rs"],
            ),
            (
                json!({"550e8400-e29b-41d4-a716-446655440000": 1, "user12345678": 2}),
                json!({"$key": "number", "$key#2": "number"}),
                vec!["550e8400", "12345678"],
            ),
        ];
        for (input, want, forbidden) in cases {
            let got = raw_shape(&input);
            assert_eq!(got, want, "input {input}");
            let text = got.to_string();
            for f in forbidden {
                assert!(!text.contains(f), "{f} leaked in {text}");
            }
        }
        let text = raw_shape(&Value::Object(wide)).to_string();
        assert!(text.contains("\"$truncated\":true") && !text.contains("widesecret"));
        let text = raw_shape(&deep).to_string();
        assert!(text.contains("\"$truncated\":true") && !text.contains("deepsecret"));
    }
}
