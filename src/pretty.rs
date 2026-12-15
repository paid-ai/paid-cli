use serde_json::{Map, Value};

use crate::json::js_entries;
use crate::ui::{Theme, strip_color};

type Record = Map<String, Value>;

fn visible_length(text: &str) -> usize {
    strip_color(text).chars().count()
}

fn pad_end(text: &str, width: usize) -> String {
    let len = visible_length(text);
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

fn truncate(text: &str, width: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".to_string();
    }
    format!("{}…", chars[..width - 1].iter().collect::<String>())
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

pub fn render_result(value: &Value, width: usize, theme: &Theme, group: Option<&str>) -> String {
    let list = match value {
        Value::Array(items) => Some(items),
        Value::Object(map) => map.get("data").and_then(Value::as_array),
        _ => None,
    };
    if let Some(list) = list {
        if list.is_empty() {
            return theme.muted(&format!("No {} found.", noun_for(group)));
        }
        let rows: Vec<&Record> = list.iter().filter_map(Value::as_object).collect();
        if rows.len() != list.len() {
            return crate::json::pretty(value, None);
        }
        let pagination = value.get("pagination").and_then(Value::as_object);
        return format!(
            "{}\n\n{}",
            render_table(&rows, width, theme),
            pagination_line(rows.len(), pagination, theme)
        );
    }
    if let Value::Object(map) = value
        && !map.is_empty()
    {
        return format!(
            "{}\n\n{} {}",
            render_record(map, width, theme),
            theme.lime("--json"),
            theme.muted("for every field, as JSON")
        );
    }
    match value {
        Value::String(text) => text.clone(),
        other => crate::json::pretty(other, None),
    }
}

fn noun_for(group: Option<&str>) -> String {
    match group.filter(|g| !g.is_empty()) {
        None => "results".to_string(),
        Some(group) => {
            let words = group.replace('-', " ");
            if words.ends_with('s') {
                words
            } else {
                format!("{words}s")
            }
        }
    }
}

fn pagination_line(count: usize, pagination: Option<&Record>, theme: &Theme) -> String {
    let number = |key: &str| pagination.and_then(|p| p.get(key)).and_then(Value::as_f64);
    let offset = number("offset").unwrap_or(0.0);
    let total = number("total");
    let range = format!(
        "{}–{}",
        locale_number(offset + 1.0),
        locale_number(offset + count as f64)
    );
    let of = total
        .map(|t| format!(" of {}", locale_number(t)))
        .unwrap_or_default();
    let dot = theme.muted(" · ");
    let has_more = pagination.and_then(|p| p.get("hasMore")) == Some(&Value::Bool(true));
    let more = if has_more {
        format!(
            "{dot}{} {}",
            theme.muted("next page:"),
            theme.lime(&format!(
                "--offset {}",
                crate::json::f64_to_js(offset + count as f64)
            ))
        )
    } else {
        String::new()
    };
    format!(
        "{}{more}{dot}{} {}",
        theme.muted(&format!("{range}{of}")),
        theme.lime("--json"),
        theme.muted("for every field")
    )
}

const COLUMN_GROUPS: &[&[&str]] = &[
    &["id"],
    &["displayNumber", "number"],
    &["name", "displayName", "title", "email", "key", "slug"],
    &["status", "creationState", "state", "active"],
    &[
        "amountDue",
        "amountRemaining",
        "invoiceTotal",
        "totalAmount",
        "orderAmount",
        "amount",
        "balance",
        "total",
    ],
    &["paymentStatus"],
    &["externalId", "customerId"],
    &["dueDate", "startDate", "createdAt"],
];

fn has_value(rows: &[&Record], key: &str) -> bool {
    rows.iter().any(|row| match row.get(key) {
        None | Some(Value::Null) | Some(Value::Object(_)) | Some(Value::Array(_)) => false,
        Some(_) => true,
    })
}

fn pick_columns(rows: &[&Record]) -> Vec<String> {
    let mut picked: Vec<String> = Vec::new();
    for group in COLUMN_GROUPS {
        if let Some(key) = group.iter().find(|candidate| has_value(rows, candidate))
            && !picked.iter().any(|p| p == key)
        {
            picked.push(key.to_string());
        }
    }
    if picked.len() >= 3 {
        return picked;
    }
    let mut keys: Vec<&String> = Vec::new();
    for row in rows {
        for (key, _) in js_entries(row) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    for key in keys {
        if picked.len() >= 5 {
            break;
        }
        if !picked.contains(key) && has_value(rows, key) {
            picked.push(key.clone());
        }
    }
    picked
}

fn header_label(key: &str) -> String {
    if key == "id" {
        return "ID".to_string();
    }
    let lower = split_camel(key).to_lowercase();
    let words: Vec<String> = lower.split(" ").map(upper_acronyms).collect();
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn split_camel(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let mut out = String::with_capacity(key.len() + 4);
    let mut index = 0;
    while index < chars.len() {
        out.push(chars[index]);
        if (chars[index].is_ascii_lowercase() || chars[index].is_ascii_digit())
            && chars.get(index + 1).is_some_and(char::is_ascii_uppercase)
        {
            out.push(' ');
            out.push(chars[index + 1]);
            index += 2;
            continue;
        }
        index += 1;
    }
    out
}

fn upper_acronyms(word: &str) -> String {
    let mut out = String::new();
    let mut current = String::new();
    let flush = |current: &mut String, out: &mut String| {
        if matches!(
            current.as_str(),
            "id" | "vat" | "url" | "uri" | "api" | "po"
        ) {
            out.push_str(&current.to_uppercase());
        } else {
            out.push_str(current);
        }
        current.clear();
    };
    for c in word.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            current.push(c);
        } else {
            flush(&mut current, &mut out);
            out.push(c);
        }
    }
    flush(&mut current, &mut out);
    out
}

fn render_table(rows: &[&Record], width: usize, theme: &Theme) -> String {
    const GAP: usize = 2;
    const READABLE: usize = 28;
    let cells = |keys: &[String]| -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| {
                keys.iter()
                    .map(|key| format_value(key, row.get(key), row, theme, false))
                    .collect()
            })
            .collect()
    };
    let widths_of = |keys: &[String], body: &[Vec<String>]| -> Vec<usize> {
        keys.iter()
            .enumerate()
            .map(|(index, key)| {
                body.iter()
                    .map(|line| visible_length(&line[index]))
                    .chain(std::iter::once(visible_length(&header_label(key))))
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    };
    let total =
        |widths: &[usize]| widths.iter().sum::<usize>() + GAP * widths.len().saturating_sub(1);

    let mut columns = pick_columns(rows);
    let mut body = cells(&columns);
    let mut widths = widths_of(&columns, &body);
    while columns.len() > 2 && total(&widths) > width {
        let shrinkable = widths
            .iter()
            .max()
            .copied()
            .unwrap_or(0)
            .saturating_sub(READABLE);
        if total(&widths).saturating_sub(shrinkable) <= width {
            break;
        }
        columns.pop();
        body = cells(&columns);
        widths = widths_of(&columns, &body);
    }
    if total(&widths) > width
        && let Some(widest) = widths
            .iter()
            .enumerate()
            .max_by_key(|(i, w)| (**w, usize::MAX - i))
            .map(|(i, _)| i)
    {
        let over = total(&widths) - width;
        widths[widest] = widths[widest].saturating_sub(over).max(8);
    }
    let line = |values: &[String]| -> String {
        values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let width = widths[index];
                let fitted = if visible_length(value) > width {
                    truncate(&strip_color(value), width)
                } else {
                    value.clone()
                };
                if index == values.len() - 1 {
                    fitted
                } else {
                    pad_end(&fitted, width)
                }
            })
            .collect::<Vec<_>>()
            .join(&" ".repeat(GAP))
            .trim_end()
            .to_string()
    };
    let header: Vec<String> = columns.iter().map(|key| header_label(key)).collect();
    std::iter::once(theme.muted(&line(&header)))
        .chain(body.iter().map(|values| {
            let painted: Vec<String> = values
                .iter()
                .enumerate()
                .map(|(column, value)| {
                    if column == 0 {
                        theme.green(value)
                    } else {
                        value.clone()
                    }
                })
                .collect();
            line(&painted)
        }))
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_record(record: &Record, width: usize, theme: &Theme) -> String {
    let first = pick_columns(&[record]);
    let mut keys = first.clone();
    for (key, _) in js_entries(record) {
        if !first.contains(key) {
            keys.push(key.clone());
        }
    }
    let label_width = keys
        .iter()
        .map(|key| header_label(key).chars().count())
        .max()
        .unwrap_or(0)
        .min(28);
    let value_width = width.saturating_sub(label_width + 2).max(20);
    keys.iter()
        .map(|key| {
            let value = record.get(key);
            let shown = match value {
                Some(Value::Object(map)) if !map.is_empty() => compact_object(map, theme),
                _ => format_value(key, value, record, theme, true),
            };
            let fitted = if visible_length(&shown) > value_width {
                truncate(&strip_color(&shown), value_width)
            } else {
                shown
            };
            let label = pad_end(&truncate(&header_label(key), label_width), label_width);
            let fitted = if key == "id" {
                theme.green(&fitted)
            } else {
                fitted
            };
            format!("{}  {fitted}", theme.muted(&label))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn compact_object(value: &Record, theme: &Theme) -> String {
    let entries: Vec<(&String, &Value)> = js_entries(value)
        .into_iter()
        .filter(|(_, item)| {
            !matches!(item, Value::Null | Value::Object(_) | Value::Array(_))
                && item.as_str() != Some("")
        })
        .collect();
    if entries.is_empty() {
        let nested = value
            .values()
            .any(|item| is_record(item) || item.as_array().is_some_and(|a| !a.is_empty()));
        return theme.muted(if nested { "{…}" } else { "—" });
    }
    if value.contains_key("line1") || value.contains_key("city") {
        return entries
            .iter()
            .map(|(_, item)| crate::json::js_string(item))
            .collect::<Vec<_>>()
            .join(", ");
    }
    entries
        .iter()
        .map(|(key, item)| format!("{} {}", theme.muted(key), crate::json::js_string(item)))
        .collect::<Vec<_>>()
        .join(&theme.muted(" · "))
}

fn money_key(key: &str) -> bool {
    let lower = key.to_lowercase();
    [
        "amount",
        "total",
        "due",
        "paid",
        "remaining",
        "balance",
        "price",
        "cost",
        "tax",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

fn format_value(
    key: &str,
    value: Option<&Value>,
    row: &Record,
    theme: &Theme,
    detailed: bool,
) -> String {
    match value {
        None | Some(Value::Null) => theme.muted("—"),
        Some(Value::String(s)) if s.is_empty() => theme.muted("—"),
        Some(Value::Bool(b)) => {
            if *b {
                "yes".to_string()
            } else {
                theme.muted("no")
            }
        }
        Some(Value::Number(n)) => {
            let number = n.as_f64().unwrap_or(0.0);
            if let Some(currency) = row.get("currency").and_then(Value::as_str)
                && money_key(key)
            {
                let decimals = row
                    .get("currencyDecimals")
                    .and_then(Value::as_f64)
                    .unwrap_or(2.0);
                return format_money(number, currency, decimals);
            }
            locale_number(number)
        }
        Some(Value::String(text)) => {
            if is_iso_date(text) {
                return if detailed {
                    format_timestamp(text)
                } else {
                    format_date(text)
                };
            }
            let lower = key.to_lowercase();
            if lower.contains("status") || lower.ends_with("state") {
                return paint_status(text, theme);
            }
            collapse_whitespace(text)
        }
        Some(Value::Array(items)) => theme.muted(&if items.is_empty() {
            "none".to_string()
        } else {
            format!("{} items", items.len())
        }),
        Some(Value::Object(_)) => theme.muted("{…}"),
    }
}

fn collapse_whitespace(original: &str) -> String {
    let mut out = String::with_capacity(original.len());
    let mut in_space = false;
    for c in original.chars() {
        if c.is_whitespace() {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

fn paint_status(text: &str, theme: &Theme) -> String {
    let key: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    match key.as_str() {
        "active" | "paid" | "posted" | "succeeded" | "completed" | "approved" | "enabled"
        | "sent" => theme.green(text),
        "pending" | "draft" | "processing" | "scheduled" | "trialing" | "notsent" | "open" => {
            theme.amber(text)
        }
        "failed" | "void" | "voided" | "overdue" | "churned" | "canceled" | "cancelled"
        | "disabled" | "archived" | "uncollectible" => theme.red(text),
        _ => text.to_string(),
    }
}

fn decimal_digits(value: f64) -> (String, i32) {
    let exp_form = format!("{:e}", value.abs());
    let (mantissa, exponent) = exp_form.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    (digits, exponent.parse::<i32>().unwrap() + 1)
}

fn round_decimal(value: f64, places: usize) -> (String, String) {
    if value == 0.0 || !value.is_finite() {
        return ("0".to_string(), "0".repeat(places));
    }
    let (digits, point) = decimal_digits(value);
    let (mut all, int_len) = if point <= 0 {
        (format!("{}{digits}", "0".repeat((-point) as usize)), 0usize)
    } else if point as usize >= digits.len() {
        (
            format!("{digits}{}", "0".repeat(point as usize - digits.len())),
            point as usize,
        )
    } else {
        (digits.clone(), point as usize)
    };
    let keep = int_len + places;
    if all.len() < keep {
        all.push_str(&"0".repeat(keep - all.len()));
    }
    let round_up = all.as_bytes().get(keep).is_some_and(|b| *b >= b'5');
    let mut kept: Vec<u8> = all.as_bytes()[..keep].to_vec();
    let mut int_len = int_len;
    if round_up {
        let mut index = kept.len();
        loop {
            if index == 0 {
                kept.insert(0, b'1');
                int_len += 1;
                break;
            }
            index -= 1;
            if kept[index] == b'9' {
                kept[index] = b'0';
            } else {
                kept[index] += 1;
                break;
            }
        }
    }
    let text = String::from_utf8(kept).unwrap();
    let integer = text[..int_len].trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    (integer.to_string(), text[int_len..].to_string())
}

fn group_thousands(integer: &str) -> String {
    let bytes = integer.as_bytes();
    let mut out = String::new();
    for (index, b) in bytes.iter().enumerate() {
        if index > 0 && (bytes.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

pub fn locale_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "∞" } else { "-∞" }.to_string();
    }
    let (integer, fraction) = round_decimal(value, 3);
    let fraction = fraction.trim_end_matches('0');
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let grouped = group_thousands(&integer);
    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    }
}

fn currency_symbol(code: &str) -> Option<&'static str> {
    Some(match code {
        "AUD" => "A$",
        "BRL" => "R$",
        "CAD" => "CA$",
        "CNY" => "CN¥",
        "EUR" => "€",
        "GBP" => "£",
        "HKD" => "HK$",
        "ILS" => "₪",
        "INR" => "₹",
        "JPY" => "¥",
        "KRW" => "₩",
        "MXN" => "MX$",
        "NZD" => "NZ$",
        "PHP" => "₱",
        "TWD" => "NT$",
        "USD" => "$",
        "VND" => "₫",
        "XAF" => "FCFA",
        "XCD" => "EC$",
        "XCG" => "Cg.",
        "XOF" => "F\u{202f}CFA",
        "XPF" => "CFPF",
        _ => return None,
    })
}

fn format_money(minor: f64, currency: &str, decimals: f64) -> String {
    let places = decimals.max(0.0) as usize;
    let value = minor / 10f64.powi(places as i32);
    let valid = currency.len() == 3
        && currency.bytes().all(|b| b.is_ascii_alphabetic())
        && decimals.fract() == 0.0
        && decimals <= 100.0;
    if !valid {
        return format!("{} {currency}", to_fixed(value, places));
    }
    let code = currency.to_ascii_uppercase();
    let symbol = match currency_symbol(&code) {
        Some(symbol) => symbol.to_string(),
        None => code,
    };
    let spacer = if symbol.ends_with(|c: char| c.is_alphabetic() || c == '.') {
        "\u{a0}"
    } else {
        ""
    };
    let (integer, fraction) = round_decimal(value, places);
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let amount = if fraction.is_empty() {
        group_thousands(&integer)
    } else {
        format!("{}.{fraction}", group_thousands(&integer))
    };
    format!("{sign}{symbol}{spacer}{amount}")
}

fn to_fixed(value: f64, places: usize) -> String {
    let (integer, fraction) = round_decimal(value, places);
    let sign = if value < 0.0 { "-" } else { "" };
    if places == 0 {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{fraction}")
    }
}

fn is_iso_date(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 10 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'-' {
        return false;
    }
    if !b[5..7].iter().all(u8::is_ascii_digit)
        || b[7] != b'-'
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let rest = &text[10..];
    if rest.is_empty() {
        return true;
    }
    let Some(time) = rest.strip_prefix('T') else {
        return false;
    };
    let time = time.strip_suffix('Z').unwrap_or(time);
    !time.is_empty()
        && time
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b':' || b == b'.')
}

pub fn parse_date(text: &str) -> Option<i64> {
    let year: i64 = text.get(..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let Some(time) = text.get(11..) else {
        return Some(days * 86_400_000);
    };
    let utc = time.ends_with('Z');
    let time = time.trim_end_matches('Z');
    let (hms, fraction) = match time.split_once('.') {
        Some((hms, fraction)) => (hms, Some(fraction)),
        None => (time, None),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    if !(2..=3).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.len() != 2 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if fraction.is_some() && parts.len() != 3 {
        return None;
    }
    let hour: i64 = parts[0].parse().ok()?;
    let minute: i64 = parts[1].parse().ok()?;
    let second: i64 = parts.get(2).map_or(Some(0), |s| s.parse().ok())?;
    let millis: i64 = match fraction {
        None => 0,
        Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            format!("{f:0<3}")[..3].parse().ok()?
        }
        Some(_) => return None,
    };
    let end_of_day = hour == 24 && minute == 0 && second == 0 && millis == 0;
    if (hour > 23 && !end_of_day) || minute > 59 || second > 59 {
        return None;
    }
    let local = days * 86_400_000 + ((hour * 60 + minute) * 60 + second) * 1000 + millis;
    Some(if utc {
        local
    } else {
        local - local_offset_seconds(local / 1000) * 1000
    })
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        month,
        day,
    )
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn date_text(millis: i64) -> String {
    let (year, month, day) = civil_from_days(millis.div_euclid(86_400_000));
    format!("{} {day}, {year}", MONTHS[(month - 1) as usize])
}

fn format_date(text: &str) -> String {
    parse_date(text).map_or_else(|| text.to_string(), date_text)
}

fn format_timestamp(text: &str) -> String {
    let Some(millis) = parse_date(text) else {
        return text.to_string();
    };
    if text.ends_with("T00:00:00Z") || text.ends_with("T00:00:00.000Z") || !text.contains('T') {
        return date_text(millis);
    }
    let local = millis + local_offset_seconds(millis.div_euclid(1000)) * 1000;
    let minutes_of_day = local.rem_euclid(86_400_000) / 60_000;
    let (hour, minute) = (minutes_of_day / 60, minutes_of_day % 60);
    let (hour12, meridiem) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{}, {hour12}:{minute:02} {meridiem}", date_text(local))
}

pub fn iso_timestamp(millis: i64) -> String {
    let (year, month, day) = civil_from_days(millis.div_euclid(86_400_000));
    let millis_of_day = millis.rem_euclid(86_400_000);
    let seconds_of_day = millis_of_day / 1000;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds_of_day / 3600,
        seconds_of_day / 60 % 60,
        seconds_of_day % 60,
        millis_of_day % 1000
    )
}

pub fn local_clock(text: &str) -> Option<String> {
    let millis = parse_date(text)?;
    let local = millis + local_offset_seconds(millis.div_euclid(1000)) * 1000;
    let seconds_of_day = local.rem_euclid(86_400_000) / 1000;
    Some(format!(
        "{:02}:{:02}:{:02}",
        seconds_of_day / 3600,
        seconds_of_day / 60 % 60,
        seconds_of_day % 60
    ))
}

#[cfg(unix)]
fn local_offset_seconds(epoch_seconds: i64) -> i64 {
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: std::ffi::c_long,
        zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm {
        sec: 0,
        min: 0,
        hour: 0,
        mday: 0,
        mon: 0,
        year: 0,
        wday: 0,
        yday: 0,
        isdst: 0,
        gmtoff: 0,
        zone: std::ptr::null(),
    };
    let result = unsafe { localtime_r(&epoch_seconds, &mut tm) };
    if result.is_null() {
        0
    } else {
        tm.gmtoff as i64
    }
}

#[cfg(windows)]
fn local_offset_seconds(epoch_seconds: i64) -> i64 {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SystemTimeToTzSpecificLocalTime(
            time_zone: *const std::ffi::c_void,
            universal: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
    }
    let (year, month, day) = civil_from_days(epoch_seconds.div_euclid(86_400));
    let seconds_of_day = epoch_seconds.rem_euclid(86_400);
    let (Ok(year), Ok(month), Ok(day)) = (
        u16::try_from(year),
        u16::try_from(month),
        u16::try_from(day),
    ) else {
        return 0;
    };
    let universal = SystemTime {
        year,
        month,
        day,
        hour: (seconds_of_day / 3600) as u16,
        minute: (seconds_of_day / 60 % 60) as u16,
        second: (seconds_of_day % 60) as u16,
        ..SystemTime::default()
    };
    let mut local = SystemTime::default();
    let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &universal, &mut local) };
    if ok == 0 {
        return 0;
    }
    let local_seconds = days_from_civil(
        i64::from(local.year),
        i64::from(local.month),
        i64::from(local.day),
    ) * 86_400
        + i64::from(local.hour) * 3600
        + i64::from(local.minute) * 60
        + i64::from(local.second);
    local_seconds - epoch_seconds
}

#[cfg(not(any(unix, windows)))]
fn local_offset_seconds(_epoch_seconds: i64) -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_like_to_locale_string() {
        assert_eq!(locale_number(1234567.89123), "1,234,567.891");
        assert_eq!(locale_number(-0.0005), "-0.001");
        assert_eq!(locale_number(0.0015), "0.002");
        assert_eq!(locale_number(-0.0001), "-0");
        assert_eq!(locale_number(1e21), "1,000,000,000,000,000,000,000");
        assert_eq!(locale_number(2.5e-7), "0");
    }

    #[test]
    fn money_like_intl() {
        assert_eq!(format_money(-123450.0, "USD", 2.0), "-$1,234.50");
        assert_eq!(format_money(500.0, "CHF", 2.0), "CHF\u{a0}5.00");
        assert_eq!(format_money(123450.0, "usd", 0.0), "$123,450");
        assert_eq!(format_money(100.0, "US", 2.0), "1.00 US");
    }

    #[test]
    fn dates_like_javascript() {
        assert_eq!(format_date("2026-12-01"), "Dec 1, 2026");
        assert_eq!(format_date("2026-02-30"), "Mar 2, 2026");
        assert_eq!(format_date("2026-13-01"), "2026-13-01");
        assert_eq!(format_date("2026-12-01T24:00:00Z"), "Dec 2, 2026");
        assert_eq!(format_timestamp("2026-12-01T00:00:00.000Z"), "Dec 1, 2026");
    }

    #[test]
    fn header_labels() {
        assert_eq!(header_label("externalId"), "External ID");
        assert_eq!(header_label("vatNumber"), "VAT number");
        assert_eq!(header_label("id"), "ID");
    }
}
