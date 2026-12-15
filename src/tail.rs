use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde_json::Value;

use crate::command::{Value as OptValue, Values};
use crate::config::Globals;
use crate::ops::{CliOperation, OperationManifest};
use crate::request::{self, ApiError};
use crate::ui::{Stream, Theme, color_enabled, pad_end};
use crate::{build_operation_request, json, oauth, pretty, tree};

const BUSY_INTERVAL: Duration = Duration::from_secs(1);
const QUIET_INTERVAL: Duration = Duration::from_secs(5);
const REPLAY_WINDOW_MS: i64 = 30_000;
const CREATED_AT_GTE: &str = "createdAt[gte]";
const FULL_PAGE: &str = "100";

#[derive(Default)]
struct Seen {
    started_at_ms: Option<i64>,
    newest_ms: Option<i64>,
    ids: HashMap<String, i64>,
}

impl Seen {
    fn floor_ms(&self) -> Option<i64> {
        let replay_from = self.newest_ms.map(|newest| newest - REPLAY_WINDOW_MS);
        match (replay_from, self.started_at_ms) {
            (Some(replay_from), Some(started_at)) => Some(replay_from.max(started_at)),
            (replay_from, started_at) => replay_from.or(started_at),
        }
    }
}

enum Poll {
    Logs(Vec<Value>),
    Retry(anyhow::Error),
}

pub fn run(manifest: &OperationManifest, filters: &Values, globals: &Globals) -> Result<()> {
    let words = ["request-logs".to_string(), "list".to_string()];
    let op = tree::find_operation(manifest, &words)
        .ok_or_else(|| anyhow!("This CLI was built without the request logs API."))?;
    let human = !globals.json && (globals.pretty || Stream::Stdout.is_tty());
    let theme = Theme::new(human && color_enabled(Stream::Stdout));
    let mut seen = Seen {
        started_at_ms: start_from(filters)?,
        ..Seen::default()
    };
    let mut first_poll = true;
    loop {
        let delay = match poll(manifest, op, filters, &seen, first_poll, globals)? {
            Poll::Logs(pages) => {
                let fresh = take_new(&mut seen, pages);
                if first_poll && seen.started_at_ms.is_none() {
                    seen.started_at_ms = fresh.iter().map(created_at_ms).min();
                }
                first_poll = false;
                match print_logs(&fresh, human, &theme) {
                    Err(error) if error.kind() == ErrorKind::BrokenPipe => return Ok(()),
                    result => result?,
                }
                next_delay(!fresh.is_empty())
            }
            Poll::Retry(error) => {
                eprintln!(
                    "{}",
                    theme.muted(&format!("Retrying in 5s: {}", first_line(&error)))
                );
                QUIET_INTERVAL
            }
        };
        std::thread::sleep(delay);
    }
}

fn start_from(filters: &Values) -> Result<Option<i64>> {
    let Some(text) = filters.get(CREATED_AT_GTE).and_then(OptValue::as_str) else {
        return Ok(None);
    };
    pretty::parse_date(text).map(Some).ok_or_else(|| {
        anyhow!("--created-at[gte] must be a date-time, e.g. 2026-12-15T10:00:00Z. Got \"{text}\".")
    })
}

fn poll(
    manifest: &OperationManifest,
    op: &CliOperation,
    filters: &Values,
    seen: &Seen,
    first_poll: bool,
    globals: &Globals,
) -> Result<Poll> {
    let mut values = filters.clone();
    if let Some(floor) = seen.floor_ms() {
        values.insert(
            CREATED_AT_GTE.into(),
            OptValue::Str(pretty::iso_timestamp(floor)),
        );
    }
    let newest_page_only = first_poll && !values.contains_key(CREATED_AT_GTE);
    if !newest_page_only {
        values.insert("limit".into(), OptValue::Str(FULL_PAGE.into()));
    }
    let mut logs = Vec::new();
    loop {
        let built = match build_operation_request(manifest, op, &values, None, None, globals) {
            Ok(built) => built,
            Err(error) if oauth::is_temporary(&error) => return Ok(Poll::Retry(error)),
            Err(error) => return Err(error),
        };
        let page = match request::execute(built, globals.timeout_ms.unwrap_or(30_000)) {
            Ok(page) => page,
            Err(error) if is_retryable(&error) => return Ok(Poll::Retry(error)),
            Err(error) => return Err(error),
        };
        if let Some(data) = page.get("data").and_then(Value::as_array) {
            logs.extend(data.iter().cloned());
        }
        let next_cursor = page.get("nextCursor").and_then(Value::as_str);
        let has_more = page.get("hasMore").and_then(Value::as_bool) == Some(true);
        match next_cursor {
            Some(cursor) if has_more && !newest_page_only => {
                values.insert("cursor".into(), OptValue::Str(cursor.to_string()));
            }
            _ => return Ok(Poll::Logs(logs)),
        }
    }
}

fn is_retryable(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<ApiError>() {
        Some(api) => api.status == 429 || api.status >= 500,
        None => true,
    }
}

fn first_line(error: &anyhow::Error) -> String {
    error.to_string().lines().next().unwrap_or("").to_string()
}

fn next_delay(found_logs: bool) -> Duration {
    if found_logs {
        BUSY_INTERVAL
    } else {
        QUIET_INTERVAL
    }
}

fn text<'a>(log: &'a Value, field: &str) -> &'a str {
    log.get(field).and_then(Value::as_str).unwrap_or("")
}

fn created_at_ms(log: &Value) -> i64 {
    pretty::parse_date(text(log, "createdAt")).unwrap_or(i64::MIN)
}

fn take_new(seen: &mut Seen, newest_first: Vec<Value>) -> Vec<Value> {
    let floor = seen.floor_ms();
    let mut fresh = Vec::new();
    for log in newest_first.into_iter().rev() {
        let created_at = created_at_ms(&log);
        if floor.is_some_and(|floor| created_at < floor) {
            continue;
        }
        if seen
            .ids
            .insert(text(&log, "id").to_string(), created_at)
            .is_some()
        {
            continue;
        }
        fresh.push(log);
    }
    seen.newest_ms = fresh.iter().map(created_at_ms).chain(seen.newest_ms).max();
    if let Some(floor) = seen.floor_ms() {
        seen.ids.retain(|_, created_at| *created_at >= floor);
    }
    fresh
}

fn print_logs(logs: &[Value], human: bool, theme: &Theme) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for log in logs {
        let line = if human {
            human_line(log, theme)
        } else {
            json::compact(log)
        };
        writeln!(out, "{line}")?;
    }
    out.flush()
}

fn human_line(log: &Value, theme: &Theme) -> String {
    let created_at = text(log, "createdAt");
    let time = pretty::local_clock(created_at).unwrap_or_else(|| created_at.to_string());
    let status = log.get("status").and_then(Value::as_u64).unwrap_or(0);
    let status_text = if status < 400 {
        theme.green(&status.to_string())
    } else {
        theme.red(&status.to_string())
    };
    let duration = log
        .get("durationMs")
        .and_then(Value::as_u64)
        .map(|ms| format!("{ms}ms"))
        .unwrap_or_default();
    let error_code = log
        .pointer("/error/code")
        .and_then(Value::as_str)
        .map(|code| format!("  {}", theme.amber(code)))
        .unwrap_or_default();
    format!(
        "{}  {} {}  {status_text}  {duration}{error_code}  {}",
        theme.muted(&time),
        pad_end(text(log, "method"), 6),
        text(log, "path"),
        theme.muted(text(log, "id")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(id: &str, created_at: &str) -> Value {
        json!({ "id": id, "createdAt": created_at })
    }

    fn ids(logs: &[Value]) -> Vec<&str> {
        logs.iter().map(|log| text(log, "id")).collect()
    }

    fn at(text: &str) -> i64 {
        pretty::parse_date(text).unwrap()
    }

    #[test]
    fn prints_a_poll_oldest_first() {
        let mut seen = Seen::default();
        let fresh = take_new(
            &mut seen,
            vec![
                log("c", "2026-12-15T10:00:03.000Z"),
                log("b", "2026-12-15T10:00:02.000Z"),
                log("a", "2026-12-15T10:00:01.000Z"),
            ],
        );
        assert_eq!(ids(&fresh), ["a", "b", "c"]);
        assert_eq!(seen.newest_ms, Some(at("2026-12-15T10:00:03.000Z")));
    }

    #[test]
    fn asks_again_from_thirty_seconds_before_the_newest_log() {
        let mut seen = Seen::default();
        take_new(&mut seen, vec![log("a", "2026-12-15T10:00:40.250Z")]);
        assert_eq!(
            seen.floor_ms().map(pretty::iso_timestamp).as_deref(),
            Some("2026-12-15T10:00:10.250Z")
        );
    }

    #[test]
    fn never_asks_from_before_the_start() {
        let mut seen = Seen {
            started_at_ms: Some(at("2026-12-15T10:00:30.000Z")),
            ..Seen::default()
        };
        take_new(&mut seen, vec![log("a", "2026-12-15T10:00:40.000Z")]);
        assert_eq!(seen.floor_ms(), Some(at("2026-12-15T10:00:30.000Z")));
    }

    #[test]
    fn skips_the_logs_it_already_printed() {
        let mut seen = Seen::default();
        take_new(
            &mut seen,
            vec![
                log("b", "2026-12-15T10:00:02.000Z"),
                log("a", "2026-12-15T10:00:02.000Z"),
            ],
        );
        let fresh = take_new(
            &mut seen,
            vec![
                log("d", "2026-12-15T10:00:03.000Z"),
                log("c", "2026-12-15T10:00:02.000Z"),
                log("b", "2026-12-15T10:00:02.000Z"),
                log("a", "2026-12-15T10:00:02.000Z"),
            ],
        );
        assert_eq!(ids(&fresh), ["c", "d"]);
    }

    #[test]
    fn prints_a_slow_request_that_turns_up_after_newer_ones() {
        let mut seen = Seen::default();
        take_new(&mut seen, vec![log("fast", "2026-12-15T10:00:05.000Z")]);
        let fresh = take_new(
            &mut seen,
            vec![
                log("fast", "2026-12-15T10:00:05.000Z"),
                log("slow", "2026-12-15T10:00:01.000Z"),
                log("ancient", "2026-12-15T09:59:00.000Z"),
            ],
        );
        assert_eq!(ids(&fresh), ["slow"]);
        assert_eq!(seen.newest_ms, Some(at("2026-12-15T10:00:05.000Z")));
    }

    #[test]
    fn forgets_logs_once_they_fall_out_of_the_window() {
        let mut seen = Seen::default();
        take_new(&mut seen, vec![log("old", "2026-12-15T10:00:00.000Z")]);
        take_new(&mut seen, vec![log("new", "2026-12-15T10:01:00.000Z")]);
        assert_eq!(seen.ids.keys().collect::<Vec<_>>(), ["new"]);
    }

    #[test]
    fn an_empty_poll_changes_nothing() {
        let mut seen = Seen::default();
        take_new(&mut seen, vec![log("a", "2026-12-15T10:00:01.000Z")]);
        assert!(take_new(&mut seen, vec![log("a", "2026-12-15T10:00:01.000Z")]).is_empty());
        assert!(take_new(&mut seen, Vec::new()).is_empty());
        assert_eq!(seen.newest_ms, Some(at("2026-12-15T10:00:01.000Z")));
    }

    #[test]
    fn prints_a_log_once_when_two_pages_both_hold_it() {
        let mut seen = Seen::default();
        let fresh = take_new(
            &mut seen,
            vec![
                log("c", "2026-12-15T10:00:03.000Z"),
                log("c", "2026-12-15T10:00:03.000Z"),
                log("b", "2026-12-15T10:00:02.000Z"),
            ],
        );
        assert_eq!(ids(&fresh), ["b", "c"]);
    }

    #[test]
    fn refuses_a_start_it_cannot_read_instead_of_crashing() {
        for text in ["2026", "x", "2026-1", "20é6-12-15"] {
            let filters = Values::from([(CREATED_AT_GTE.into(), OptValue::Str(text.into()))]);
            let error = start_from(&filters).unwrap_err().to_string();
            assert!(
                error.starts_with("--created-at[gte] must be a date-time"),
                "{error}"
            );
        }
        let filters = Values::from([(
            CREATED_AT_GTE.into(),
            OptValue::Str("2026-12-15T10:00:00Z".into()),
        )]);
        assert_eq!(
            start_from(&filters).unwrap(),
            Some(at("2026-12-15T10:00:00Z"))
        );
        assert_eq!(start_from(&Values::new()).unwrap(), None);
    }

    #[test]
    fn retries_a_sign_in_server_that_cannot_be_reached() {
        let unreachable = anyhow::Error::from(oauth::OAuthError {
            message: "Couldn't reach https://api.paid.ai".into(),
            temporary: true,
        });
        let revoked = anyhow::Error::from(oauth::OAuthError {
            message: "Your Paid CLI sign-in has expired or was revoked.".into(),
            temporary: false,
        });
        assert!(oauth::is_temporary(&unreachable));
        assert!(!oauth::is_temporary(&revoked));
    }

    #[test]
    fn polls_every_second_while_busy_and_every_five_when_quiet() {
        assert_eq!(next_delay(true), Duration::from_secs(1));
        assert_eq!(next_delay(false), Duration::from_secs(5));
    }

    #[test]
    fn retries_outages_but_not_refusals() {
        let api = |status| {
            anyhow::Error::from(ApiError {
                status,
                response: Value::Null,
                request_id: None,
            })
        };
        assert!(is_retryable(&api(503)));
        assert!(is_retryable(&api(429)));
        assert!(!is_retryable(&api(401)));
        assert!(!is_retryable(&api(400)));
        assert!(is_retryable(&anyhow!(
            "Couldn't reach https://api.paid.ai."
        )));
    }

    #[test]
    fn writes_one_plain_line_per_log() {
        let line = human_line(
            &json!({
                "id": "req_1",
                "createdAt": "not a date",
                "method": "POST",
                "path": "/v1/customers",
                "status": 404,
                "durationMs": 42,
                "error": { "code": "resource_missing" }
            }),
            &Theme::new(false),
        );
        assert_eq!(
            line,
            "not a date  POST   /v1/customers  404  42ms  resource_missing  req_1"
        );
    }
}
