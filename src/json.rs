use serde_json::{Map, Number, Value};

use crate::ui::Theme;

pub fn compact(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, None, 0, None);
    out
}

pub fn pretty(value: &Value, theme: Option<&Theme>) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Some(2), 0, theme);
    out
}

fn write_value(
    out: &mut String,
    value: &Value,
    indent: Option<usize>,
    depth: usize,
    theme: Option<&Theme>,
) {
    match value {
        Value::Null => paint(out, "null", theme, Theme::amber),
        Value::Bool(b) => paint(out, if *b { "true" } else { "false" }, theme, Theme::amber),
        Value::Number(n) => {
            let text = number_to_js(n);
            if text == "NaN" || text.contains("Infinity") {
                paint(out, "null", theme, Theme::amber);
            } else {
                paint(out, &text, theme, Theme::lime);
            }
        }
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, depth + 1);
                write_value(out, item, indent, depth + 1, theme);
            }
            newline(out, indent, depth);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (index, (key, item)) in js_entries(map).into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, depth + 1);
                match theme {
                    Some(theme) => {
                        let mut quoted = String::new();
                        write_string(&mut quoted, key);
                        out.push_str(&theme.green(&quoted));
                    }
                    None => write_string(out, key),
                }
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write_value(out, item, indent, depth + 1, theme);
            }
            newline(out, indent, depth);
            out.push('}');
        }
    }
}

fn paint(out: &mut String, text: &str, theme: Option<&Theme>, style: fn(&Theme, &str) -> String) {
    match theme {
        Some(theme) => out.push_str(&style(theme, text)),
        None => out.push_str(text),
    }
}

fn newline(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', width * depth));
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn js_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut indexes: Vec<(u32, (&String, &Value))> = Vec::new();
    let mut others = Vec::new();
    for entry in map {
        match array_index(entry.0) {
            Some(index) => indexes.push((index, entry)),
            None => others.push(entry),
        }
    }
    indexes.sort_by_key(|(index, _)| *index);
    indexes
        .into_iter()
        .map(|(_, entry)| entry)
        .chain(others)
        .collect()
}

fn array_index(key: &str) -> Option<u32> {
    if key.is_empty()
        || (key.len() > 1 && key.starts_with('0'))
        || !key.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index != u32::MAX)
}

pub fn number_to_js(number: &Number) -> String {
    const SAFE: u64 = 1 << 53;
    if let Some(u) = number.as_u64()
        && u <= SAFE
    {
        return u.to_string();
    }
    if let Some(i) = number.as_i64()
        && i.unsigned_abs() <= SAFE
    {
        return i.to_string();
    }
    f64_to_js(number.as_f64().unwrap_or(f64::NAN))
}

pub fn f64_to_js(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let exp_form = format!("{:e}", value.abs());
    let (mantissa, exponent) = exp_form.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().unwrap() + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e_sign = if e < 0 { "-" } else { "+" };
        if k == 1 {
            format!("{digits}e{e_sign}{}", e.abs())
        } else {
            format!("{}.{}e{e_sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    format!("{sign}{body}")
}

pub fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_js(n),
        Value::String(s) => s.clone(),
        Value::Array(items) => js_join(items, ","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

pub fn js_join(items: &[Value], separator: &str) -> String {
    items
        .iter()
        .map(|item| match item {
            Value::Null => String::new(),
            other => js_string(other),
        })
        .collect::<Vec<_>>()
        .join(separator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        for (value, expected) in [
            (1.0, "1"),
            (1.5, "1.5"),
            (1e21, "1e+21"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (123456789012345680000.0, "123456789012345680000"),
            (-2.5e-10, "-2.5e-10"),
            (0.1 + 0.2, "0.30000000000000004"),
        ] {
            assert_eq!(f64_to_js(value), expected);
        }
        let big: Value = serde_json::from_str("12345678901234567890").unwrap();
        assert_eq!(compact(&big), "12345678901234567000");
    }

    #[test]
    fn objects_enumerate_index_keys_first() {
        let value: Value = serde_json::from_str(r#"{"b":1,"10":2,"a":3,"2":4,"01":5}"#).unwrap();
        assert_eq!(compact(&value), r#"{"2":4,"10":2,"b":1,"a":3,"01":5}"#);
    }

    #[test]
    fn pretty_matches_json_stringify() {
        let value = json!({"a": [1, {"b": null}], "c": {}, "d": [], "e": "x\u{1}\"y"});
        assert_eq!(
            pretty(&value, None),
            "{\n  \"a\": [\n    1,\n    {\n      \"b\": null\n    }\n  ],\n  \"c\": {},\n  \"d\": [],\n  \"e\": \"x\\u0001\\\"y\"\n}"
        );
    }
}
