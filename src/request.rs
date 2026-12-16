use std::io::Read;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value};

use crate::body::{self, BodyFlag, dynamic_query_flag_name, flag_name};
use crate::command::{Value as OptValue, Values};
use crate::ops::{CliOperation, CliParameter};

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub response: Value,
    pub request_id: Option<String>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Paid API request failed with {}", self.status)
    }
}

impl std::error::Error for ApiError {}

pub struct Dated<'a> {
    pub path_prefix: &'a str,
    pub spec_version: &'a str,
    pub api_version: Option<&'a str>,
    pub betas: &'a [String],
    pub idempotency_key: Option<String>,
}

pub struct RequestAuth<'a> {
    pub api_key: &'a str,
    pub base_url: &'a str,
    pub organization_id: Option<&'a str>,
}

fn option_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if (c == '-' || c == '_')
            && let Some(next) = chars.peek()
            && next.is_ascii_lowercase()
        {
            out.push(next.to_ascii_uppercase());
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

pub fn operation_value<'a>(values: &'a Values, parameter: &CliParameter) -> Option<&'a OptValue> {
    let flag = flag_name(&parameter.name);
    if flag != crate::spec::kebab_case(&parameter.name) {
        return values.get(&option_key(&flag));
    }
    values
        .get(&option_key(&parameter.name))
        .or_else(|| values.get(&parameter.name))
        .or_else(|| values.get(&flag_name(&parameter.name)))
}

fn blank(value: Option<&OptValue>) -> bool {
    value.is_none() || matches!(value, Some(OptValue::Str(s)) if s.is_empty())
}

pub fn is_dated_reserved_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "paid-version" | "paid-beta" | "idempotency-key"
    )
}

pub fn sends_idempotency_key(operation: &CliOperation) -> bool {
    operation.is_v1() && (operation.method == "POST" || operation.method == "PATCH")
}

fn trimmed(value: Option<&str>) -> Option<String> {
    crate::config::trimmed(value)
}

pub fn read_request_body(
    operation: &CliOperation,
    values: &Values,
    body_args: &[String],
    flags: &[BodyFlag],
) -> Result<Option<Value>> {
    let file = values
        .get("file")
        .and_then(OptValue::as_str)
        .and_then(|f| trimmed(Some(f)));
    let from_stdin = values.get("stdin").is_some();
    let data: Vec<String> = match values.get("data") {
        Some(OptValue::List(items)) => items.clone(),
        Some(other) => vec![other.to_js_string()],
        None => Vec::new(),
    };
    let name = operation.invocation_name();

    if !operation.has_json_body {
        if file.is_some() || from_stdin || !body_args.is_empty() || !data.is_empty() {
            bail!("{name} does not accept a JSON request body.");
        }
        return Ok(None);
    }
    if file.is_some() && from_stdin {
        bail!("Use only one of --file or --stdin.");
    }

    let base: Option<Value> = if let Some(file) = &file {
        let text =
            std::fs::read_to_string(file).map_err(|error| anyhow!(node_fs_error(&error, file)))?;
        Some(parse_json(&text, file)?)
    } else if from_stdin {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        Some(parse_json(&text, "stdin")?)
    } else {
        None
    };

    let pairs = if body_args.is_empty() {
        Map::new()
    } else {
        body::body_from_pairs(body_args).map_err(anyhow::Error::msg)?
    };
    let data_body = body::body_from_data(&data, &operation.request_body_schema_fields)
        .map_err(anyhow::Error::msg)?;
    let flag_body =
        body::body_from_flags(flags, |flag| values.get(&option_key(&flag.flag)).cloned())
            .map_err(anyhow::Error::msg)?;
    let from_line = body::deep_merge(body::deep_merge(pairs, data_body), flag_body);

    let had_base = base.is_some();
    let body = match base {
        Some(Value::Object(base)) => body::deep_merge(base, from_line),
        Some(other) => {
            if !from_line.is_empty() {
                bail!(
                    "The body from --file or --stdin isn't a JSON object, so flags and -d can't add to it."
                );
            }
            return Ok(Some(other));
        }
        None => from_line,
    };

    let missing: Vec<&BodyFlag> = flags
        .iter()
        .filter(|f| f.required && !body.contains_key(&f.field))
        .collect();
    if !missing.is_empty() {
        let named: Vec<String> = missing.iter().map(|f| format!("--{}", f.flag)).collect();
        let usage: Vec<String> = missing
            .iter()
            .map(|f| {
                format!(
                    "--{} <{}>",
                    f.flag,
                    if f.kind == body::Kind::Json {
                        "json"
                    } else {
                        "value"
                    }
                )
            })
            .collect();
        bail!(
            "Missing {}\n  paid {name} {}\n  paid {name} --help shows every field",
            named.join(", "),
            usage.join(" ")
        );
    }
    if body.is_empty() && !had_base {
        if operation.request_body_required {
            bail!(
                "Give {name} a body: its field flags, -d key=value, --file or --stdin.\n  paid {name} --help shows every field"
            );
        }
        return Ok(None);
    }
    Ok(Some(Value::Object(body)))
}

fn parse_json(text: &str, source: &str) -> Result<Value> {
    serde_json::from_str(text).map_err(|error| anyhow!("Invalid JSON from {source}: {error}"))
}

fn node_fs_error(error: &std::io::Error, path: &str) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => format!("ENOENT: no such file or directory, open '{path}'"),
        std::io::ErrorKind::PermissionDenied => format!("EACCES: permission denied, open '{path}'"),
        _ => format!("{error}, open '{path}'"),
    }
}

pub struct BuiltRequest {
    pub method: String,
    pub url: String,
    pub origin: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

pub fn build_request(
    operation: &CliOperation,
    values: &Values,
    auth: &RequestAuth,
    body: Option<&Value>,
    dated: Option<&Dated>,
) -> Result<BuiltRequest> {
    let path_prefix = if operation.is_v1() {
        dated.map_or("", |d| d.path_prefix)
    } else {
        ""
    };
    let base = format!("{}{path_prefix}", auth.base_url.trim_end_matches('/'));
    let mut path = operation.path.clone();
    for parameter in operation.parameters.iter().filter(|p| p.location == "path") {
        let value = operation_value(values, parameter);
        if blank(value) {
            bail!("--{} is required.", flag_name(&parameter.name));
        }
        path = path.replacen(
            &format!("{{{}}}", parameter.name),
            &encode_uri_component(&value.unwrap().to_js_string()),
            1,
        );
    }
    let origin = url_origin(&base)?;

    let mut query: Vec<(String, String)> = Vec::new();
    for parameter in operation
        .parameters
        .iter()
        .filter(|p| p.location == "query")
    {
        let value = operation_value(values, parameter);
        if blank(value) {
            if parameter.required {
                bail!("--{} is required.", flag_name(&parameter.name));
            }
            continue;
        }
        if parameter.schema_type == "object" {
            let entries: Vec<String> = match value.unwrap() {
                OptValue::List(items) => items.clone(),
                other => vec![other.to_js_string()],
            };
            let flag = flag_name(&parameter.name);
            for entry in entries {
                match entry.find('=').filter(|i| *i > 0) {
                    Some(separator) => query.push((
                        format!("{}[{}]", parameter.name, &entry[..separator]),
                        entry[separator + 1..].to_string(),
                    )),
                    None => bail!("--{flag} expects <key>=<value>, got \"{entry}\"."),
                }
            }
            continue;
        }
        let items: Vec<String> = match value.unwrap() {
            OptValue::List(items) => items.clone(),
            OptValue::Str(text) if text.contains(',') => {
                text.split(',').map(|v| v.trim().to_string()).collect()
            }
            other => vec![other.to_js_string()],
        };
        for item in items {
            query.push((parameter.name.clone(), item));
        }
    }
    if let Some(prefix) = &operation.dynamic_query_prefix {
        let flag = dynamic_query_flag_name(prefix);
        let entries: Vec<String> = match values.get(&crate::command::camelcase(&flag)) {
            Some(OptValue::List(items)) => items.clone(),
            Some(other) => vec![other.to_js_string()],
            None => Vec::new(),
        };
        for entry in entries {
            match entry.find('=').filter(|i| *i > 0) {
                Some(separator) => query.push((
                    format!("{prefix}{}", &entry[..separator]),
                    entry[separator + 1..].to_string(),
                )),
                None => bail!("--{flag} expects <key>=<value>, got \"{entry}\"."),
            }
        }
    }

    let mut headers: Vec<(String, String)> = vec![
        ("Accept".into(), "application/json".into()),
        ("Authorization".into(), format!("Bearer {}", auth.api_key)),
    ];
    let set_header = |headers: &mut Vec<(String, String)>, name: &str, value: String| {
        headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        headers.push((name.to_string(), value));
    };
    for parameter in operation.parameters.iter().filter(|p| {
        p.location == "header" && !(operation.is_v1() && is_dated_reserved_header(&p.name))
    }) {
        let value = operation_value(values, parameter);
        if blank(value) {
            if parameter.required {
                bail!("--{} is required.", flag_name(&parameter.name));
            }
            continue;
        }
        set_header(&mut headers, &parameter.name, value.unwrap().to_js_string());
    }
    if operation.is_v1() {
        let Some(dated) = dated else {
            bail!(
                "{} is a /v1 command and needs its spec version.",
                operation.invocation_name()
            );
        };
        let version = trimmed(dated.api_version)
            .or_else(|| trimmed(std::env::var("PAID_API_VERSION").ok().as_deref()))
            .or_else(|| trimmed(Some(dated.spec_version)));
        let is_before_spec = version
            .as_deref()
            .is_some_and(|version| version < dated.spec_version);
        if let Some(version) = version {
            set_header(&mut headers, "Paid-Version", version);
        }
        if sends_idempotency_key(operation) {
            let key = trimmed(dated.idempotency_key.as_deref())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            set_header(&mut headers, "Idempotency-Key", key);
        }
        let betas: Vec<String> = dated
            .betas
            .iter()
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .collect();
        if let Some(malformed) = betas.iter().find(|b| !is_beta_entry(b)) {
            bail!(
                "--beta expects name=vN, the header value \"paid betas list\" shows (for example customers=v1), got \"{malformed}\"."
            );
        }
        let graduated = operation
            .graduated_beta
            .as_deref()
            .filter(|_| is_before_spec);
        let own = trimmed(operation.beta.as_deref()).or_else(|| trimmed(graduated));
        let mut sent: Vec<String> = Vec::new();
        for beta in own.into_iter().chain(betas) {
            if !sent.contains(&beta) {
                sent.push(beta);
            }
        }
        if !sent.is_empty() {
            set_header(&mut headers, "Paid-Beta", sent.join(","));
        }
    }
    if let Some(organization_id) = auth.organization_id.filter(|id| !id.is_empty()) {
        set_header(
            &mut headers,
            "X-Paid-Organization-Id",
            organization_id.to_string(),
        );
    }
    let body = body.map(|body| {
        set_header(&mut headers, "Content-Type", "application/json".into());
        crate::json::compact(body)
    });

    let mut url = format!("{base}{path}");
    if !query.is_empty() {
        let encoded: Vec<String> = query
            .iter()
            .map(|(k, v)| format!("{}={}", form_urlencode(k), form_urlencode(v)))
            .collect();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&encoded.join("&"));
    }
    Ok(BuiltRequest {
        method: operation.method.clone(),
        url,
        origin,
        headers,
        body,
    })
}

fn is_beta_entry(beta: &str) -> bool {
    let Some((name, version)) = beta.split_once('=') else {
        return false;
    };
    let digits = version.strip_prefix('v').unwrap_or("");
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
}

fn url_origin(base: &str) -> Result<String> {
    let Some((scheme, rest)) = base.split_once("://") else {
        bail!("Invalid URL");
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.is_empty() {
        bail!("Invalid URL");
    }
    Ok(format!(
        "{}://{}",
        scheme.to_ascii_lowercase(),
        authority.to_ascii_lowercase()
    ))
}

pub fn encode_uri_component(text: &str) -> String {
    percent_encode(
        text,
        |b| b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b),
        false,
    )
}

pub fn form_urlencode(text: &str) -> String {
    percent_encode(
        text,
        |b| b.is_ascii_alphanumeric() || b"*-._".contains(&b),
        true,
    )
}

fn percent_encode(text: &str, keep: impl Fn(u8) -> bool, space_as_plus: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if keep(byte) {
            out.push(byte as char);
        } else if space_as_plus && byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn execute(request: BuiltRequest, timeout_ms: u64) -> Result<Value> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(timeout_ms)))
        .http_status_as_error(false)
        .user_agent(concat!("paid-cli/", env!("PAID_CLI_VERSION")))
        .build()
        .into();
    let mut builder = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(&request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    let result = match request.body {
        Some(body) => agent.run(builder.body(body)?),
        None => agent.run(builder.body(())?),
    };
    let mut response = match result {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => {
            let seconds = (timeout_ms as f64 / 1000.0 + 0.5).floor();
            bail!(
                "Paid didn't answer within {seconds}s.\nWait longer with --timeout-ms {}.",
                timeout_ms * 2
            );
        }
        Err(error) => bail!(
            "Couldn't reach {}.\n{}. Check the API URL with paid profile.",
            request.origin,
            reach_reason(&error, &request.origin)
        ),
    };

    let status = response.status().as_u16();
    let request_id = response
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let text = response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_string()?;
    let payload = if text.is_empty() {
        Value::Null
    } else if content_type.contains("application/json") {
        serde_json::from_str(&text)?
    } else {
        Value::String(text)
    };
    if !(200..300).contains(&status) {
        return Err(ApiError {
            status,
            response: payload,
            request_id,
        }
        .into());
    }
    Ok(payload)
}

fn reach_reason(error: &ureq::Error, origin: &str) -> String {
    let (scheme, authority) = origin.split_once("://").unwrap_or(("https", origin));
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    if let ureq::Error::Io(io) = error {
        return match io.kind() {
            std::io::ErrorKind::ConnectionRefused => {
                let port = authority
                    .rsplit_once(':')
                    .map(|(_, port)| port.to_string())
                    .unwrap_or_else(|| if scheme == "http" { "80" } else { "443" }.to_string());
                format!("connect ECONNREFUSED {host}:{port}")
            }
            _ => io.to_string(),
        };
    }
    if let ureq::Error::HostNotFound = error {
        return format!("getaddrinfo ENOTFOUND {host}");
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_javascript() {
        assert_eq!(
            encode_uri_component("a b/c?d=é!"),
            "a%20b%2Fc%3Fd%3D%C3%A9!"
        );
        assert_eq!(form_urlencode("a b&c=d~"), "a+b%26c%3Dd%7E");
        assert_eq!(option_key("external_id"), "externalId");
        assert_eq!(option_key("x-Api"), "x-Api");
    }

    #[test]
    fn checks_beta_entries() {
        assert!(is_beta_entry("customers=v1"));
        assert!(!is_beta_entry("Customers=v1"));
        assert!(!is_beta_entry("customers=1"));
    }

    #[test]
    fn a_parameter_named_like_a_global_option_reads_its_own_flag() {
        let parameter = CliParameter {
            name: "apiKey".into(),
            location: "query".into(),
            required: false,
            description: String::new(),
            schema_type: "string".into(),
            enum_values: Vec::new(),
        };
        assert_eq!(flag_name(&parameter.name), "query-api-key");
        let mut values = Values::new();
        values.insert("apiKey".into(), OptValue::Str("pk_secret".into()));
        assert!(operation_value(&values, &parameter).is_none());
        values.insert("queryApiKey".into(), OptValue::Str("key_7Rm2Vd".into()));
        assert_eq!(
            operation_value(&values, &parameter).map(OptValue::to_js_string),
            Some("key_7Rm2Vd".into())
        );
    }
}
