use serde_json::{Map, Value};

use crate::command::Value as OptValue;
use crate::ops::{CliOperation, CliSchemaField};
use crate::spec::kebab_case;

const RESERVED: [&str; 16] = [
    "api-key",
    "api-version",
    "base-url",
    "beta",
    "data",
    "env",
    "file",
    "help",
    "idempotency-key",
    "json",
    "legacy-base-url",
    "org",
    "pretty",
    "stdin",
    "timeout-ms",
    "version",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    String,
    Number,
    Boolean,
    StringList,
    Json,
}

#[derive(Clone, Debug)]
pub struct BodyFlag {
    pub field: String,
    pub flag: String,
    pub kind: Kind,
    pub required: bool,
    pub nullable: bool,
    pub description: String,
    pub enum_values: Vec<Value>,
}

pub fn kind_of(ty: &str) -> Kind {
    if ty.starts_with("string") {
        Kind::String
    } else if ty == "integer" || ty == "number" {
        Kind::Number
    } else if ty == "boolean" {
        Kind::Boolean
    } else if ty == "list<string>" {
        Kind::StringList
    } else {
        Kind::Json
    }
}

const GLOBAL_OPTIONS: [&str; 11] = [
    "api-key",
    "api-version",
    "base-url",
    "beta",
    "env",
    "json",
    "legacy-base-url",
    "org",
    "pretty",
    "region",
    "timeout-ms",
];

pub fn flag_name(name: &str) -> String {
    let flag = kebab_case(name);
    if GLOBAL_OPTIONS.contains(&flag.as_str()) {
        format!("query-{flag}")
    } else {
        flag
    }
}

pub fn dynamic_query_flag_name(prefix: &str) -> String {
    flag_name(prefix.trim_end_matches(|c: char| c == '_' || c.is_whitespace()))
}

pub fn field_flags_for(operation: &CliOperation) -> Vec<BodyFlag> {
    if !operation.has_json_body {
        return Vec::new();
    }
    let mut taken: Vec<String> = operation
        .parameters
        .iter()
        .map(|p| flag_name(&p.name))
        .collect();
    if let Some(prefix) = &operation.dynamic_query_prefix {
        taken.push(dynamic_query_flag_name(prefix));
    }
    let mut flags: Vec<BodyFlag> = Vec::new();
    for field in &operation.request_body_schema_fields {
        if field.path.contains(['.', '[']) {
            continue;
        }
        let flag = kebab_case(&field.path);
        if RESERVED.contains(&flag.as_str())
            || taken.contains(&flag)
            || flags.iter().any(|f| f.flag == flag)
        {
            continue;
        }
        let description = field.cli_description.clone().unwrap_or_else(|| {
            if !field.description.is_empty() {
                field.description.clone()
            } else if field.ty == "string" {
                String::new()
            } else {
                field
                    .ty
                    .strip_prefix("string ")
                    .unwrap_or(&field.ty)
                    .to_string()
            }
        });
        flags.push(BodyFlag {
            field: field.path.clone(),
            flag,
            kind: kind_of(&field.ty),
            required: field.requirement == "required",
            nullable: field.nullable,
            description,
            enum_values: field.enum_values.clone(),
        });
    }
    flags
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Key(String),
    Index(usize),
    Append,
}

fn parse_data_key(key: &str) -> Result<Vec<Part>, String> {
    let trimmed = key.trim();
    let head_len = trimmed.find(['[', '.']).unwrap_or(trimmed.len());
    if head_len == 0 {
        return Err(format!("-d needs a field name before \"=\": \"{key}\""));
    }
    let mut parts = vec![Part::Key(trimmed[..head_len].to_string())];
    let mut rest = &trimmed[head_len..];
    let unreadable = || format!("Can't read -d key \"{key}\". Use a[b][c]=value or a.b.c=value.");
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('[') {
            let close = after.find(']').ok_or_else(unreadable)?;
            let inner = &after[..close];
            parts.push(if inner.is_empty() {
                Part::Append
            } else if inner.bytes().all(|b| b.is_ascii_digit()) {
                Part::Index(inner.parse().map_err(|_| unreadable())?)
            } else {
                Part::Key(inner.to_string())
            });
            rest = &after[close + 1..];
        } else if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if end == 0 {
                return Err(unreadable());
            }
            parts.push(Part::Key(after[..end].to_string()));
            rest = &after[end..];
        } else {
            return Err(unreadable());
        }
    }
    Ok(parts)
}

fn coerce(raw: &str, kind: Option<Kind>, nullable: bool, label: &str) -> Result<Value, String> {
    if nullable && raw == "null" {
        return Ok(Value::Null);
    }
    match kind {
        Some(Kind::String | Kind::StringList) => Ok(Value::String(raw.to_string())),
        Some(Kind::Number) => js_number(raw)
            .filter(|_| !raw.trim().is_empty())
            .ok_or_else(|| format!("{label} must be a number, got \"{raw}\".")),
        Some(Kind::Boolean) => match raw {
            "true" | "" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(format!("{label} must be true or false, got \"{raw}\".")),
        },
        Some(Kind::Json) => serde_json::from_str(raw).map_err(|_| {
            format!("{label} takes JSON, e.g. '{{\"key\":\"value\"}}', or set its fields one by one with -d.")
        }),
        None => Ok(guess(raw)),
    }
}

fn js_number(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Value::from(0));
    }
    let parsed = if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok().map(|n| n as f64)
    } else if let Some(bin) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        u64::from_str_radix(bin, 2).ok().map(|n| n as f64)
    } else if let Some(oct) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        u64::from_str_radix(oct, 8).ok().map(|n| n as f64)
    } else {
        match trimmed {
            "Infinity" | "+Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            _ if trimmed
                .bytes()
                .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
                && !trimmed.contains("inf") =>
            {
                trimmed.parse::<f64>().ok()
            }
            _ => None,
        }
    }?;
    Some(number_value(parsed))
}

pub fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

fn guess(raw: &str) -> Value {
    match raw {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        "null" => return Value::Null,
        _ => {}
    }
    if is_simple_number(raw) {
        return js_number(raw).unwrap_or(Value::Null);
    }
    if (raw.starts_with('{') || raw.starts_with('['))
        && let Ok(value) = serde_json::from_str(raw)
    {
        return value;
    }
    Value::String(raw.to_string())
}

fn is_simple_number(raw: &str) -> bool {
    let unsigned = raw.strip_prefix('-').unwrap_or(raw);
    let (int, frac) = match unsigned.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (unsigned, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(int) && frac.is_none_or(digits)
}

fn set_path(target: &mut Map<String, Value>, parts: &[Part], value: Value) {
    let container = |next: Option<&Part>| match next {
        Some(Part::Index(_) | Part::Append) => Value::Array(Vec::new()),
        _ => Value::Object(Map::new()),
    };
    let Part::Key(first) = &parts[0] else {
        unreachable!()
    };
    if parts.len() == 1 {
        target.insert(first.clone(), value);
        return;
    }
    let entry = target.entry(first.clone()).or_insert(Value::Null);
    if !entry.is_object() && !entry.is_array() {
        *entry = container(parts.get(1));
    }
    let mut cursor = entry;
    for (index, part) in parts.iter().enumerate().skip(1) {
        let is_last = index == parts.len() - 1;
        let next = parts.get(index + 1);
        let slot: &mut Value = match cursor {
            Value::Array(items) => {
                let position = match part {
                    Part::Append => items.len(),
                    Part::Index(i) => *i,
                    Part::Key(key) => match key.parse::<usize>() {
                        Ok(i) => i,
                        Err(_) => return,
                    },
                };
                if items.len() <= position {
                    items.resize(position + 1, Value::Null);
                }
                &mut items[position]
            }
            Value::Object(map) => {
                let key = match part {
                    Part::Key(key) => key.clone(),
                    Part::Index(i) => i.to_string(),
                    Part::Append => "[]".to_string(),
                };
                map.entry(key).or_insert(Value::Null)
            }
            _ => return,
        };
        if is_last {
            *slot = value;
            return;
        }
        if !slot.is_object() && !slot.is_array() {
            *slot = container(next);
        }
        cursor = slot;
    }
}

pub fn deep_merge(mut a: Map<String, Value>, b: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in b {
        match (a.get_mut(&key), value) {
            (Some(Value::Object(existing)), Value::Object(incoming)) => {
                *existing = deep_merge(std::mem::take(existing), incoming);
            }
            (Some(slot), incoming) => *slot = incoming,
            (None, incoming) => {
                a.insert(key, incoming);
            }
        }
    }
    a
}

fn schema_path(parts: &[Part], element: bool) -> String {
    let named = if element {
        &parts[..parts.len() - 1]
    } else {
        parts
    };
    let mut path = String::new();
    for part in named {
        match part {
            Part::Key(name) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(name);
            }
            Part::Index(_) | Part::Append => path.push_str("[]"),
        }
    }
    path
}

pub fn body_from_data(
    pairs: &[String],
    fields: &[CliSchemaField],
) -> Result<Map<String, Value>, String> {
    let mut body = Map::new();
    for pair in pairs {
        let separator = pair
            .find('=')
            .filter(|i| *i > 0)
            .ok_or_else(|| format!("-d expects key=value, got \"{pair}\"."))?;
        let key = &pair[..separator];
        let parts = parse_data_key(key)?;
        let element = matches!(parts.last(), Some(Part::Append | Part::Index(_)));
        let field = fields
            .iter()
            .find(|f| f.path == schema_path(&parts, element));
        let kind = field.map(|f| {
            if element && f.ty == "list<string>" {
                Kind::String
            } else {
                kind_of(&f.ty)
            }
        });
        let nullable = field.is_some_and(|f| f.nullable && !element);
        let value = coerce(&pair[separator + 1..], kind, nullable, &format!("-d {key}"))?;
        set_path(&mut body, &parts, value);
    }
    Ok(body)
}

pub fn body_from_flags(
    flags: &[BodyFlag],
    read: impl Fn(&BodyFlag) -> Option<OptValue>,
) -> Result<Map<String, Value>, String> {
    let mut body = Map::new();
    for flag in flags {
        let Some(raw) = read(flag) else { continue };
        let label = format!("--{}", flag.flag);
        let value = match (flag.kind, &raw) {
            (Kind::StringList, OptValue::List(items)) => {
                Value::Array(items.iter().cloned().map(Value::String).collect())
            }
            (Kind::StringList, other) => Value::Array(vec![Value::String(other.to_js_string())]),
            (Kind::Boolean, OptValue::Bool(true)) => Value::Bool(true),
            (kind, other) => coerce(&other.to_js_string(), Some(kind), flag.nullable, &label)?,
        };
        body.insert(flag.field.clone(), value);
    }
    Ok(body)
}

pub fn nested_data_paths(operation: &CliOperation) -> Vec<(String, String)> {
    operation
        .request_body_schema_fields
        .iter()
        .filter(|field| field.path.contains('.'))
        .map(|field| {
            let mut segments = field.path.split('.');
            let head = segments.next().unwrap_or("");
            let rest: String = segments.map(|part| format!("[{part}]")).collect();
            (format!("{head}{rest}"), field.ty.clone())
        })
        .collect()
}

pub fn body_from_pairs(pairs: &[String]) -> Result<Map<String, Value>, String> {
    let mut body = Map::new();
    for pair in pairs {
        let separator = match (pair.find('='), pair.find(':')) {
            (Some(e), Some(c)) => Some(e.min(c)),
            (e, c) => e.or(c),
        };
        let separator = separator.filter(|i| *i > 0).ok_or_else(|| {
            format!("Invalid body shorthand \"{pair}\". Use key=value or key:value.")
        })?;
        let key = pair[..separator].trim();
        let raw = pair[separator + 1..].trim();
        let value = parse_scalar(raw)?;
        let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return Err("Body shorthand keys cannot be empty.".to_string());
        }
        let mut cursor = &mut body;
        for part in &parts[..parts.len() - 1] {
            let entry = cursor.entry(part.to_string()).or_insert(Value::Null);
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            cursor = entry.as_object_mut().unwrap();
        }
        cursor.insert(parts[parts.len() - 1].to_string(), value);
    }
    Ok(body)
}

fn parse_scalar(value: &str) -> Result<Value, String> {
    match value {
        "true" => Ok(Value::Bool(true)),
        "false" => Ok(Value::Bool(false)),
        "null" => Ok(Value::Null),
        _ if is_simple_number(value) => Ok(js_number(value).unwrap_or(Value::Null)),
        _ if value.starts_with('{') || value.starts_with('[') => {
            serde_json::from_str(value).map_err(|error| js_json_error(&error, value))
        }
        _ => Ok(Value::String(value.to_string())),
    }
}

pub fn js_json_error(error: &serde_json::Error, _text: &str) -> String {
    format!("{error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn field(path: &str, ty: &str) -> CliSchemaField {
        CliSchemaField {
            path: path.into(),
            ty: ty.into(),
            requirement: "optional".into(),
            description: String::new(),
            enum_values: vec![],
            nullable: false,
            cli_description: None,
            default_value: None,
            example: None,
        }
    }

    #[test]
    fn builds_bodies_from_data_pairs() {
        let fields = vec![
            field("zip", "string"),
            field("tags", "list<string>"),
            field("count", "integer"),
        ];
        let pairs: Vec<String> = [
            "zip=80202",
            "tags[]=a",
            "tags[]=b",
            "count=2",
            "lines[0][qty]=3",
            "a.b=true",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let body = body_from_data(&pairs, &fields).unwrap();
        assert_eq!(
            Value::Object(body),
            json!({"zip": "80202", "tags": ["a", "b"], "count": 2, "lines": [{"qty": 3}], "a": {"b": true}})
        );
    }

    #[test]
    fn null_clears_a_nullable_field_and_stays_text_elsewhere() {
        let nullable = |path: &str, ty: &str| CliSchemaField {
            nullable: true,
            ..field(path, ty)
        };
        let fields = vec![
            nullable("displayName", "string"),
            nullable("seats", "integer"),
            field("name", "string"),
        ];
        let pairs: Vec<String> = ["displayName=null", "seats=null", "name=null"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let body = body_from_data(&pairs, &fields).unwrap();
        assert_eq!(
            Value::Object(body),
            json!({"displayName": null, "seats": null, "name": "null"})
        );

        let flag = |name: &str, nullable: bool| BodyFlag {
            field: name.into(),
            flag: name.into(),
            kind: Kind::String,
            required: false,
            nullable,
            description: String::new(),
            enum_values: vec![],
        };
        let flags = vec![flag("displayName", true), flag("name", false)];
        let body = body_from_flags(&flags, |_| Some(OptValue::Str("null".into()))).unwrap();
        assert_eq!(
            Value::Object(body),
            json!({"displayName": null, "name": "null"})
        );
    }

    #[test]
    fn types_fields_inside_lists_from_the_schema() {
        let fields = vec![
            field("products[].plans[].features", "list<string>"),
            field("products[].plans[].seats", "integer"),
            field("products[].name", "string"),
        ];
        let pairs: Vec<String> = [
            "products[0][plans][0][features][]=100",
            "products[0][plans][0][seats]=3",
            "products[0][name]=007",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let body = body_from_data(&pairs, &fields).unwrap();
        assert_eq!(
            Value::Object(body),
            json!({"products": [{"plans": [{"features": ["100"], "seats": 3}], "name": "007"}]})
        );
    }

    #[test]
    fn rejects_bad_values() {
        let fields = vec![field("count", "integer")];
        assert_eq!(
            body_from_data(&["count=x".to_string()], &fields).unwrap_err(),
            "-d count must be a number, got \"x\"."
        );
        assert_eq!(
            body_from_data(&["=x".to_string()], &fields).unwrap_err(),
            "-d expects key=value, got \"=x\"."
        );
    }

    #[test]
    fn merges_deeply() {
        let a = json!({"a": {"b": 1, "c": 2}, "d": 1})
            .as_object()
            .unwrap()
            .clone();
        let b = json!({"a": {"c": 3}, "d": {"x": 1}})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            Value::Object(deep_merge(a, b)),
            json!({"a": {"b": 1, "c": 3}, "d": {"x": 1}})
        );
    }
}
