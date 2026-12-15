use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value};

use crate::request::form_urlencode;

const CLI_CLIENT_ID: &str = "paid-cli";
const CLI_SCOPE: &str = "openid profile email offline_access paid:cli";
const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub type Login = Map<String, Value>;

#[derive(Debug)]
pub struct OAuthError {
    pub message: String,
    pub temporary: bool,
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OAuthError {}

fn oauth_error(message: impl Into<String>) -> anyhow::Error {
    OAuthError {
        message: message.into(),
        temporary: false,
    }
    .into()
}

fn oauth_unreachable(message: impl Into<String>) -> anyhow::Error {
    OAuthError {
        message: message.into(),
        temporary: true,
    }
    .into()
}

pub fn is_temporary(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<OAuthError>()
        .is_some_and(|failure| failure.temporary)
}

pub struct Endpoints {
    pub authorization: String,
    pub token: String,
    pub device_authorization: Option<String>,
    pub revocation: Option<String>,
}

pub fn issuer_from_base_url(base_url: &str) -> Result<String> {
    let Some((scheme, rest)) = base_url.split_once("://") else {
        bail!("Invalid URL");
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.is_empty() {
        bail!("Invalid URL");
    }
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, h)| h)
        .to_ascii_lowercase();
    let scheme = scheme.to_ascii_lowercase();
    let host = match (scheme.as_str(), host.rsplit_once(':')) {
        ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_string(),
        _ => host,
    };
    Ok(format!("{scheme}://{host}"))
}

pub fn host_of(origin: &str) -> &str {
    origin.split_once("://").map_or(origin, |(_, host)| host)
}

pub fn default_resource(issuer: &str) -> String {
    format!("{issuer}/cli")
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(concat!("paid-cli/", env!("PAID_CLI_VERSION")))
        .build()
        .into()
}

struct Answer {
    status: u16,
    body: Option<Value>,
}

fn fetch_message(url: &str) -> String {
    let parses = url
        .split_once("://")
        .is_some_and(|(scheme, rest)| !scheme.is_empty() && !rest.is_empty());
    if parses {
        "fetch failed".to_string()
    } else {
        format!("Failed to parse URL from {url}")
    }
}

fn read_answer(mut response: ureq::http::Response<ureq::Body>) -> Answer {
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    Answer { status, body }
}

fn get(url: &str, bearer: Option<&str>) -> std::result::Result<Answer, ureq::Error> {
    let mut request = agent().get(url).header("Accept", "application/json");
    if let Some(token) = bearer {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    request.call().map(read_answer)
}

fn post_form(url: &str, form: &[(&str, &str)]) -> Result<(u16, Map<String, Value>)> {
    let body = form
        .iter()
        .map(|(key, value)| format!("{}={}", form_urlencode(key), form_urlencode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let answer = agent()
        .post(url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body)
        .map(read_answer)
        .map_err(|_| oauth_unreachable(fetch_message(url)))?;
    let body = match answer.body {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    Ok((answer.status, body))
}

fn string_field(body: &Map<String, Value>, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn ok(status: u16) -> bool {
    (200..300).contains(&status)
}

fn oauth_failure(body: &Map<String, Value>, fallback: &str) -> anyhow::Error {
    let code = string_field(body, "error");
    let description = string_field(body, "error_description");
    oauth_error(description.or(code).unwrap_or_else(|| fallback.to_string()))
}

pub fn discover(issuer: &str) -> Result<Endpoints> {
    let url = format!("{issuer}/.well-known/oauth-authorization-server");
    let answer = get(&url, None).map_err(|_| {
        oauth_unreachable(format!("Couldn't reach {issuer}: {}", fetch_message(&url)))
    })?;
    let body = answer.body.as_ref().and_then(Value::as_object);
    let authorization = body.and_then(|b| string_field(b, "authorization_endpoint"));
    let token = body.and_then(|b| string_field(b, "token_endpoint"));
    let (Some(body), Some(authorization), Some(token), true) =
        (body, authorization, token, ok(answer.status))
    else {
        return Err(oauth_error(format!(
            "{issuer} doesn't offer sign-in for the Paid CLI yet. Use an API key (paid login -i), or pass --legacy-base-url for an API that does."
        )));
    };
    Ok(Endpoints {
        authorization,
        token,
        device_authorization: string_field(body, "device_authorization_endpoint"),
        revocation: string_field(body, "revocation_endpoint"),
    })
}

#[derive(Default)]
pub struct CliConfig {
    pub resource: Option<String>,
    pub signed_in_url: Option<String>,
}

pub fn fetch_cli_config(issuer: &str) -> CliConfig {
    let Ok(answer) = get(&format!("{issuer}/api/identity/cli/config"), None) else {
        return CliConfig::default();
    };
    match answer.body {
        Some(Value::Object(body)) if ok(answer.status) => CliConfig {
            resource: string_field(&body, "resource"),
            signed_in_url: string_field(&body, "signedInUrl"),
        },
        _ => CliConfig::default(),
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system's random source");
    bytes
}

pub fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        let take = chunk.len() + 1;
        for i in 0..take {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub fn create_pairing_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let chars: Vec<char> = random_bytes::<8>()
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect();
    format!(
        "{}-{}",
        chars[..4].iter().collect::<String>(),
        chars[4..].iter().collect::<String>()
    )
}

pub fn create_pkce() -> (String, String) {
    use sha2::{Digest, Sha256};
    let verifier = base64url(&random_bytes::<32>());
    let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn login_from_token_response(
    issuer: &str,
    resource: &str,
    old_refresh: Option<&str>,
    body: &Map<String, Value>,
) -> Result<Login> {
    let Some(access_token) = string_field(body, "access_token") else {
        return Err(oauth_error("The sign-in returned no access token."));
    };
    let expires_in = body
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|e| *e > 0.0)
        .unwrap_or(900.0);
    let mut login = Map::new();
    login.insert("issuer".into(), issuer.into());
    login.insert("resource".into(), resource.into());
    login.insert("access_token".into(), access_token.into());
    if let Some(refresh) =
        string_field(body, "refresh_token").or_else(|| old_refresh.map(str::to_string))
    {
        login.insert("refresh_token".into(), refresh.into());
    }
    login.insert(
        "expires_at".into(),
        crate::body::number_value(now_seconds() as f64 + expires_in),
    );
    if let Some(scope) = string_field(body, "scope") {
        login.insert("scope".into(), scope.into());
    }
    Ok(login)
}

pub trait LoginIo {
    fn open_browser(&self, url: &str) -> bool;
    fn show_authorize_url(&self, url: &str, opened: bool, pairing_code: &str);
    fn show_device_code(&self, user_code: &str, verification_uri: &str, opened: bool);
    fn waiting(&self, label: &str) -> crate::ui::Spinner;
}

#[derive(Clone, Copy)]
enum Outcome {
    SignedIn,
    Cancelled,
    Failed,
}

fn fallback_page(outcome: Outcome) -> String {
    let message = match outcome {
        Outcome::SignedIn => "You're signed in to the Paid CLI. You can close this tab.",
        Outcome::Cancelled => "The Paid CLI wasn't signed in. You can close this tab.",
        Outcome::Failed => "The Paid CLI couldn't sign in. Go back to your terminal.",
    };
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Paid CLI</title><body style=\"margin:0;min-height:100vh;display:grid;place-items:center;font:15px/1.5 system-ui,sans-serif;background:#fafafa;color:#111\"><p style=\"max-width:28rem;padding:24px;text-align:center\">{message}</p></body>"
    )
}

struct Callback {
    stream: TcpStream,
    query: Vec<(String, String)>,
}

impl Callback {
    fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn respond(mut self, outcome: Outcome, signed_in_url: Option<&str>) {
        let response = match signed_in_url {
            Some(landing) => {
                let location = match outcome {
                    Outcome::SignedIn => landing.to_string(),
                    Outcome::Cancelled => set_query_param(landing, "result", "cancelled"),
                    Outcome::Failed => set_query_param(landing, "result", "failed"),
                };
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
            }
            None => {
                let page = fallback_page(outcome);
                let status = if matches!(outcome, Outcome::SignedIn) {
                    "200 OK"
                } else {
                    "400 Bad Request"
                };
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                )
            }
        };
        let _ = self.stream.write_all(response.as_bytes());
        let _ = self.stream.flush();
    }
}

fn set_query_param(url: &str, name: &str, value: &str) -> String {
    let (before_hash, hash) = match url.split_once('#') {
        Some((before, hash)) => (before, format!("#{hash}")),
        None => (url, String::new()),
    };
    let (base, query) = before_hash.split_once('?').unwrap_or((before_hash, ""));
    let mut pairs = parse_query(query);
    match pairs.iter().position(|(k, _)| k == name) {
        Some(index) => {
            pairs[index].1 = value.to_string();
            let mut seen = false;
            pairs.retain(|(k, _)| {
                if k != name {
                    return true;
                }
                let keep = !seen;
                seen = true;
                keep
            });
        }
        None => pairs.push((name.to_string(), value.to_string())),
    }
    let encoded: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", form_urlencode(k), form_urlencode(v)))
        .collect();
    format!("{base}?{}{hash}", encoded.join("&"))
}

pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (form_decode(key), form_decode(value))
        })
        .collect()
}

fn form_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => match (hex(bytes[index + 1]), hex(bytes[index + 2]))
            {
                (Some(high), Some(low)) => {
                    out.push(high * 16 + low);
                    index += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn wait_for_callback(listener: &TcpListener, timeout: Duration) -> Result<Callback> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                let mut reader = BufReader::new(stream.try_clone()?);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 0)
                    && header != "\r\n"
                    && header != "\n"
                {
                    header.clear();
                }
                let target = request_line.split_whitespace().nth(1).unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                if path != "/callback" {
                    let mut stream = stream;
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                return Ok(Callback {
                    stream,
                    query: parse_query(query),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(oauth_error("Sign-in timed out. Run paid login again."));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub fn loopback_login(
    issuer: &str,
    resource: &str,
    endpoints: &Endpoints,
    io: &dyn LoginIo,
    signed_in_url: Option<&str>,
) -> Result<Login> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let state = base64url(&random_bytes::<16>());
    let (verifier, challenge) = create_pkce();
    let pairing_code = create_pairing_code();
    let query = [
        ("response_type", "code"),
        ("client_id", CLI_CLIENT_ID),
        ("redirect_uri", &redirect_uri),
        ("scope", CLI_SCOPE),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("resource", resource),
        ("paid_pairing", &pairing_code),
    ]
    .iter()
    .map(|(k, v)| format!("{}={}", form_urlencode(k), form_urlencode(v)))
    .collect::<Vec<_>>()
    .join("&");
    let url = with_search(&endpoints.authorization, &query);
    let opened = io.open_browser(&url);
    io.show_authorize_url(&url, opened, &pairing_code);

    let wait = io.waiting("Waiting for you to finish in the browser");
    let callback = wait_for_callback(&listener, Duration::from_secs(5 * 60));
    wait.stop();
    let callback = callback?;

    let error = callback.param("error").map(str::to_string);
    let code = callback.param("code").map(str::to_string);
    let state_ok = callback.param("state") == Some(state.as_str());
    let code = match (error, code) {
        (None, Some(code)) if state_ok => code,
        (error, _) => {
            let failure = if error.as_deref() == Some("access_denied") {
                oauth_error("Sign-in was cancelled.")
            } else {
                let message = callback
                    .param("error_description")
                    .map(str::to_string)
                    .or_else(|| error.clone())
                    .unwrap_or_else(|| "The sign-in came back without a valid code.".to_string());
                oauth_error(message)
            };
            let outcome = if error.as_deref() == Some("access_denied") {
                Outcome::Cancelled
            } else {
                Outcome::Failed
            };
            callback.respond(outcome, signed_in_url);
            return Err(failure);
        }
    };

    let exchanged = post_form(
        &endpoints.token,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("client_id", CLI_CLIENT_ID),
            ("code_verifier", &verifier),
            ("resource", resource),
        ],
    )
    .and_then(|(status, body)| {
        if status != 200 {
            return Err(oauth_failure(&body, "The sign-in failed."));
        }
        login_from_token_response(issuer, resource, None, &body)
    });
    match exchanged {
        Ok(login) => {
            callback.respond(Outcome::SignedIn, signed_in_url);
            Ok(login)
        }
        Err(error) => {
            callback.respond(Outcome::Failed, signed_in_url);
            Err(error)
        }
    }
}

fn with_search(endpoint: &str, query: &str) -> String {
    let (before_hash, hash) = match endpoint.split_once('#') {
        Some((before, hash)) => (before, format!("#{hash}")),
        None => (endpoint, String::new()),
    };
    let base = before_hash
        .split_once('?')
        .map_or(before_hash, |(base, _)| base);
    let base = match base.split_once("://") {
        Some((_, rest)) if !rest.contains('/') => format!("{base}/"),
        _ => base.to_string(),
    };
    format!("{base}?{query}{hash}")
}

pub fn group_user_code(code: &str) -> String {
    if code.len() == 8 && code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_string()
    }
}

pub fn device_login(
    issuer: &str,
    resource: &str,
    endpoints: &Endpoints,
    io: &dyn LoginIo,
) -> Result<Login> {
    let Some(device_endpoint) = &endpoints.device_authorization else {
        return Err(oauth_error(format!(
            "{issuer} doesn't offer device sign-in. Run paid login without --device."
        )));
    };
    let (status, start) = post_form(
        device_endpoint,
        &[
            ("client_id", CLI_CLIENT_ID),
            ("scope", CLI_SCOPE),
            ("resource", resource),
        ],
    )?;
    let device_code = string_field(&start, "device_code");
    let user_code = string_field(&start, "user_code");
    let verification_uri = string_field(&start, "verification_uri");
    let (Some(device_code), Some(user_code), Some(verification_uri), 200) =
        (device_code, user_code, verification_uri, status)
    else {
        return Err(oauth_failure(&start, "Couldn't start device sign-in."));
    };
    let complete = string_field(&start, "verification_uri_complete")
        .unwrap_or_else(|| verification_uri.clone());
    let number =
        |key: &str, fallback: f64| start.get(key).and_then(Value::as_f64).unwrap_or(fallback);
    let expires_in = number("expires_in", 600.0);
    let mut interval =
        Duration::from_secs_f64((number("interval", 5.0) * 1000.0).max(0.0) / 1000.0);
    let deadline = Instant::now() + Duration::from_secs_f64(expires_in.max(0.0));

    let opened = io.open_browser(&complete);
    io.show_device_code(&user_code, &verification_uri, opened);
    let wait_label = || {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as f64;
        let minutes = ((left / 60_000.0).ceil() as i64).max(1);
        format!("Waiting for approval · the code expires in {minutes} min")
    };
    let wait = io.waiting(&wait_label());
    let result = (|| {
        while Instant::now() < deadline {
            std::thread::sleep(interval);
            wait.update(&wait_label());
            let (status, body) = post_form(
                &endpoints.token,
                &[
                    ("grant_type", DEVICE_CODE_GRANT),
                    ("device_code", &device_code),
                    ("client_id", CLI_CLIENT_ID),
                    ("resource", resource),
                ],
            )?;
            if status == 200 {
                return login_from_token_response(issuer, resource, None, &body);
            }
            match string_field(&body, "error").as_deref() {
                Some("authorization_pending") => continue,
                Some("slow_down") => interval += Duration::from_secs(5),
                _ if status == 429 => interval += Duration::from_secs(5),
                Some("access_denied") => return Err(oauth_error("Sign-in was denied.")),
                Some("expired_token") => break,
                _ => return Err(oauth_failure(&body, "Device sign-in failed.")),
            }
        }
        Err(oauth_error(
            "The code expired before it was approved. Run paid login again.",
        ))
    })();
    wait.stop();
    result
}

pub fn refresh_login(login: &Login) -> Result<Login> {
    let text = |key: &str| {
        login
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let Some(refresh_token) = text("refresh_token") else {
        return Err(oauth_error(
            "Your Paid CLI sign-in has expired. Run paid login again.",
        ));
    };
    let issuer = text("issuer").unwrap_or("undefined");
    let resource = text("resource").unwrap_or("undefined");
    let endpoints = discover(issuer)?;
    let (status, body) = post_form(
        &endpoints.token,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", CLI_CLIENT_ID),
            ("resource", resource),
        ],
    )?;
    if status != 200 {
        if string_field(&body, "error").as_deref() == Some("invalid_grant") {
            return Err(oauth_error(
                "Your Paid CLI sign-in has expired or was revoked. Run paid login again.",
            ));
        }
        let failure = oauth_failure(&body, "Couldn't renew the sign-in.");
        if status == 429 || status >= 500 {
            return Err(oauth_unreachable(failure.to_string()));
        }
        return Err(failure);
    }
    let fresh = login_from_token_response(issuer, resource, Some(refresh_token), &body)?;
    let mut renewed = login.clone();
    for key in ["refresh_token", "scope"] {
        if !fresh.contains_key(key) {
            renewed.shift_remove(key);
        }
    }
    for (key, value) in fresh {
        renewed.insert(key, value);
    }
    Ok(renewed)
}

pub fn revoke_login(login: &Login) -> Result<bool> {
    let text = |key: &str| {
        login
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let (token, hint) = match text("refresh_token") {
        Some(refresh) => (refresh, "refresh_token"),
        None => (text("access_token").unwrap_or("undefined"), "access_token"),
    };
    let endpoints = discover(text("issuer").unwrap_or("undefined"))?;
    let Some(revocation) = endpoints.revocation else {
        return Ok(false);
    };
    let (status, body) = post_form(
        &revocation,
        &[
            ("token", token),
            ("token_type_hint", hint),
            ("client_id", CLI_CLIENT_ID),
        ],
    )?;
    let already = string_field(&body, "error_description")
        .is_some_and(|d| d.to_lowercase().contains("revoked"));
    Ok(status == 200 || already)
}

pub struct Organization {
    pub id: String,
    pub name: String,
    pub role: String,
    pub mode: Option<String>,
}

pub struct Account {
    pub user_id: String,
    pub email: Option<String>,
    pub organizations: Vec<Organization>,
}

pub fn fetch_account(login: &Login) -> Result<Account> {
    let text = |key: &str| {
        login
            .get(key)
            .map_or("undefined".to_string(), crate::json::js_string)
    };
    let url = format!("{}/api/identity/cli/account", text("issuer"));
    let answer =
        get(&url, Some(&text("access_token"))).map_err(|_| anyhow!(fetch_message(&url)))?;
    if answer.status == 401 {
        return Err(oauth_error(
            "Your Paid CLI sign-in has expired or was revoked. Run paid login again.",
        ));
    }
    let body = answer.body.as_ref().and_then(Value::as_object);
    let user = body.and_then(|b| b.get("user")).and_then(Value::as_object);
    let organizations = body
        .and_then(|b| b.get("organizations"))
        .and_then(Value::as_array);
    let (Some(user), Some(organizations), true) = (user, organizations, ok(answer.status)) else {
        bail!(OAuthError {
            message: format!("Couldn't read your account ({}).", answer.status),
            temporary: false,
        });
    };
    let field = |value: &Value, key: &str| {
        value
            .get(key)
            .map(crate::json::js_string)
            .unwrap_or_default()
    };
    Ok(Account {
        user_id: user
            .get("id")
            .map(crate::json::js_string)
            .unwrap_or_default(),
        email: user
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_string),
        organizations: organizations
            .iter()
            .map(|o| Organization {
                id: field(o, "id"),
                name: field(o, "name"),
                role: field(o, "role"),
                mode: o.get("mode").and_then(Value::as_str).map(str::to_string),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_without_padding() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn pkce_challenge_is_sha256_of_the_verifier() {
        use sha2::{Digest, Sha256};
        let (verifier, challenge) = create_pkce();
        assert_eq!(verifier.len(), 43);
        assert_eq!(challenge, base64url(&Sha256::digest(verifier.as_bytes())));
    }

    #[test]
    fn urls() {
        assert_eq!(
            issuer_from_base_url("https://API.paid.ai:443/api/v2").unwrap(),
            "https://api.paid.ai"
        );
        assert_eq!(
            set_query_param("https://app.test/done?x=1", "result", "failed"),
            "https://app.test/done?x=1&result=failed"
        );
        assert_eq!(with_search("https://a.test", "q=1"), "https://a.test/?q=1");
        assert_eq!(
            parse_query("a=1+2&b=%41"),
            vec![("a".into(), "1 2".into()), ("b".into(), "A".into())]
        );
        assert_eq!(group_user_code("abcd2345"), "abcd-2345");
    }
}
