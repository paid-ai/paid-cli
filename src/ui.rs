use std::io::IsTerminal;

use serde_json::Value;

const LIME: (u8, u8, u8) = (0xB2, 0xE6, 0x59);
const GREEN: (u8, u8, u8) = (0x6D, 0xA5, 0x2F);
const MUTED: (u8, u8, u8) = (0x9C, 0xA3, 0xAF);
const RED: (u8, u8, u8) = (0xF8, 0x71, 0x71);
const AMBER: (u8, u8, u8) = (0xFB, 0xBF, 0x24);

#[derive(Clone, Copy)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn is_tty(self) -> bool {
        match self {
            Stream::Stdout => std::io::stdout().is_terminal(),
            Stream::Stderr => std::io::stderr().is_terminal(),
        }
    }

    pub fn columns(self) -> Option<usize> {
        if !self.is_tty() {
            return None;
        }
        terminal_columns(self)
    }
}

#[cfg(unix)]
fn terminal_columns(stream: Stream) -> Option<usize> {
    #[repr(C)]
    struct WinSize {
        rows: u16,
        cols: u16,
        x: u16,
        y: u16,
    }
    unsafe extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    const TIOCGWINSZ: std::ffi::c_ulong = 0x4008_7468;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    const TIOCGWINSZ: std::ffi::c_ulong = 0x5413;
    let fd = match stream {
        Stream::Stdout => 1,
        Stream::Stderr => 2,
    };
    let mut size = WinSize {
        rows: 0,
        cols: 0,
        x: 0,
        y: 0,
    };
    let result = unsafe { ioctl(fd, TIOCGWINSZ, &mut size as *mut WinSize) };
    (result == 0 && size.cols > 0).then_some(size.cols as usize)
}

#[cfg(not(unix))]
fn terminal_columns(_stream: Stream) -> Option<usize> {
    None
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn color_enabled(stream: Stream) -> bool {
    if env("NO_COLOR").is_some_and(|v| !v.is_empty())
        || env("TERM").as_deref() == Some("dumb")
        || env("FORCE_COLOR").as_deref() == Some("0")
    {
        return false;
    }
    if env("FORCE_COLOR").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    stream.is_tty()
}

pub fn wants_human(json: bool, stream: Stream) -> bool {
    !json && stream.is_tty()
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub enabled: bool,
}

impl Theme {
    pub fn new(enabled: bool) -> Self {
        Theme { enabled }
    }

    fn rgb(&self, (r, g, b): (u8, u8, u8), text: &str) -> String {
        self.wrap(&format!("\x1b[38;2;{r};{g};{b}m"), "\x1b[39m", text)
    }

    fn wrap(&self, open: &str, close: &str, text: &str) -> String {
        if !self.enabled || text.is_empty() {
            return text.to_string();
        }
        let mut body = text.replace(close, &format!("{close}{open}"));
        if body.contains('\n') {
            body = body
                .replace("\r\n", "\n")
                .replace('\n', &format!("{close}\n{open}"));
        }
        format!("{open}{body}{close}")
    }

    pub fn lime(&self, text: &str) -> String {
        self.rgb(LIME, text)
    }
    pub fn green(&self, text: &str) -> String {
        self.rgb(GREEN, text)
    }
    pub fn muted(&self, text: &str) -> String {
        self.rgb(MUTED, text)
    }
    pub fn red(&self, text: &str) -> String {
        self.rgb(RED, text)
    }
    pub fn amber(&self, text: &str) -> String {
        self.rgb(AMBER, text)
    }
    pub fn bold(&self, text: &str) -> String {
        self.wrap("\x1b[1m", "\x1b[22m", text)
    }
    pub fn underline(&self, text: &str) -> String {
        self.wrap("\x1b[4m", "\x1b[24m", text)
    }
    pub fn heading(&self, text: &str) -> String {
        self.lime(&self.bold(text))
    }
}

pub fn strip_color(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let rest: String = chars
                .clone()
                .skip(1)
                .take_while(|c| c.is_ascii_digit() || *c == ';')
                .collect();
            let after = chars.clone().nth(1 + rest.len());
            if after == Some('m') {
                for _ in 0..rest.len() + 2 {
                    chars.next();
                }
                continue;
            }
        }
        out.push(c);
    }
    out
}

pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn pad_end(text: &str, width: usize) -> String {
    let len = js_len(text);
    if len >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - len))
    }
}

pub struct Spinner {
    label: std::sync::Arc<std::sync::Mutex<String>>,
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(label: &str) -> Spinner {
        Spinner::start_after(label, 150)
    }

    pub fn start_after(label: &str, delay_ms: u64) -> Spinner {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(label.to_string()));
        if !Stream::Stderr.is_tty() || std::env::var_os("CI").is_some_and(|v| !v.is_empty()) {
            return Spinner {
                label: shared,
                stop: None,
                thread: None,
            };
        }
        const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let theme = Theme::new(color_enabled(Stream::Stderr));
        let label = shared.clone();
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            use std::io::Write;
            use std::sync::mpsc::RecvTimeoutError;
            use std::time::Duration;
            if receiver.recv_timeout(Duration::from_millis(delay_ms))
                != Err(RecvTimeoutError::Timeout)
            {
                return;
            }
            let mut stderr = std::io::stderr();
            let _ = write!(stderr, "\x1b[?25l");
            let mut frame = 0;
            loop {
                let text = label.lock().map(|l| l.clone()).unwrap_or_default();
                let _ = write!(stderr, "\r\x1b[2K{} {text}", theme.lime(FRAMES[frame]));
                let _ = stderr.flush();
                frame = (frame + 1) % FRAMES.len();
                if receiver.recv_timeout(Duration::from_millis(80))
                    != Err(RecvTimeoutError::Timeout)
                {
                    break;
                }
            }
            let _ = write!(stderr, "\r\x1b[2K\x1b[?25h");
            let _ = stderr.flush();
        });
        Spinner {
            label: shared,
            stop: Some(sender),
            thread: Some(thread),
        }
    }

    pub fn update(&self, label: &str) {
        if let Ok(mut current) = self.label.lock() {
            *current = label.to_string();
        }
    }

    pub fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn with_spinner<T>(label: &str, work: impl FnOnce() -> T) -> T {
    let spinner = Spinner::start(label);
    let result = work();
    spinner.stop();
    result
}

pub struct Rail<'a>(pub &'a Theme);

impl Rail<'_> {
    fn detail(&self, detail: Option<&str>) -> String {
        detail
            .filter(|d| !d.is_empty())
            .map(|d| format!("  {}", self.0.muted(d)))
            .unwrap_or_default()
    }
    pub fn step(&self, label: &str, detail: Option<&str>) -> String {
        format!(
            "{} {}{}",
            self.0.lime("◇"),
            self.0.bold(label),
            self.detail(detail)
        )
    }
    pub fn done(&self, label: &str) -> String {
        format!("{} {}", self.0.lime("◆"), self.0.bold(label))
    }
    pub fn line(&self, text: &str) -> String {
        if text.is_empty() {
            self.0.green("│")
        } else {
            format!("{} {text}", self.0.green("│"))
        }
    }
    pub fn field(&self, label: &str, value: &str) -> String {
        format!(
            "{} {}{value}",
            self.0.green("│"),
            self.0.muted(&pad_end(label, 14))
        )
    }
    pub fn end(&self, text: &str) -> String {
        format!("{} {text}", self.0.green("└"))
    }
}

const COMMON_VERBS: [&str; 5] = ["list", "get", "create", "update", "delete"];

pub fn verb_summary(names: &[String], max_width: usize) -> String {
    let mut rest: Vec<&String> = names
        .iter()
        .filter(|n| !COMMON_VERBS.contains(&n.as_str()))
        .collect();
    rest.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let ordered: Vec<&str> = COMMON_VERBS
        .iter()
        .copied()
        .filter(|verb| names.iter().any(|n| n == verb))
        .chain(rest.into_iter().map(String::as_str))
        .collect();
    let mut shown: Vec<&str> = Vec::new();
    for name in &ordered {
        let remaining = ordered.len() - shown.len() - 1;
        let mut next = shown.clone();
        next.push(name);
        let next = next.join(" · ");
        let suffix = if remaining > 0 {
            js_len(&format!(" · +{remaining}"))
        } else {
            0
        };
        if js_len(&next) + suffix > max_width {
            break;
        }
        shown.push(name);
    }
    let hidden = ordered.len() - shown.len();
    if hidden > 0 {
        format!("{} · +{hidden}", shown.join(" · "))
    } else {
        shown.join(" · ")
    }
}

pub fn render_problem(message: &str, theme: &Theme) -> String {
    let mut lines = message.split('\n');
    let first = lines.next().unwrap_or("");
    std::iter::once(format!("{} {first}", theme.red("✗")))
        .chain(lines.map(|line| theme.muted(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn field<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.as_object()?.get(key)?.as_str()
}

pub fn render_api_failure(
    status: u16,
    body: &Value,
    request_id: Option<&str>,
    group: Option<&str>,
    theme: &Theme,
) -> String {
    let code = field(body, "code");
    let details = field(body, "details").or_else(|| field(body, "message"));
    let mut lines = Vec::new();

    if code == Some("ORGANIZATION_REQUIRED") {
        lines.push(format!(
            "{} {}",
            theme.red("✗"),
            theme.bold("Choose an organization first")
        ));
        if let Some(organizations) = body.get("availableOrganizations").and_then(Value::as_array) {
            for organization in organizations.iter().filter(|o| o.is_object()) {
                lines.push(format!(
                    "  {}  {}",
                    crate::json::js_string(organization.get("name").unwrap_or(&Value::Null)),
                    theme.muted(&crate::json::js_string(
                        organization.get("id").unwrap_or(&Value::Null)
                    ))
                ));
            }
        }
        lines.push(format!(
            "{} {}",
            theme.lime("→"),
            theme.muted("paid switch <name>, or --org <id> for one command")
        ));
        return lines.join("\n");
    }

    let title = match status {
        400 => "That request isn't valid",
        401 => "Not signed in, or the credential isn't valid",
        403 => "Not allowed",
        404 => "Not found",
        409 => "That conflicts with what's already there",
        422 => "That request can't be processed",
        429 => "Too many requests",
        s if s >= 500 => "Paid couldn't complete that",
        _ => "The request failed",
    };
    lines.push(format!(
        "{} {} {}",
        theme.red("✗"),
        theme.bold(title),
        theme.muted(&format!("({status})"))
    ));
    if let Some(details) = details.filter(|d| !d.is_empty()) {
        let reasons: Vec<&str> = if code == Some("VALIDATION_ERROR") {
            split_semicolons(details)
        } else {
            vec![details]
        };
        for reason in reasons.into_iter().filter(|r| !r.is_empty()) {
            lines.push(format!("  {} {reason}", theme.muted("•")));
        }
    } else if let Value::String(text) = body
        && !text.trim().is_empty()
    {
        let units: Vec<u16> = text.trim().encode_utf16().take(300).collect();
        lines.push(format!("  {}", String::from_utf16_lossy(&units)));
    }
    if let Some(hint) = hint_for(status, group) {
        lines.push(format!("{} {}", theme.lime("→"), theme.muted(&hint)));
    }
    if let Some(id) = request_id
        && status >= 500
    {
        lines.push(theme.muted(&format!("  Request ID {id}")));
    }
    lines.join("\n")
}

fn split_semicolons(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find(';') {
        parts.push(&rest[..index]);
        rest = rest[index + 1..].trim_start_matches(char::is_whitespace);
    }
    parts.push(rest);
    parts
}

fn hint_for(status: u16, group: Option<&str>) -> Option<String> {
    match status {
        401 => Some("paid login, or check the API key in use: paid whoami".into()),
        403 => {
            Some("Your role in this organization, or the API key's scopes, don't allow it".into())
        }
        404 => group
            .filter(|g| !g.is_empty())
            .map(|g| format!("paid {g} list shows what there is")),
        429 => Some("Wait a moment, then try again".into()),
        s if s >= 500 => Some("Try again. If it keeps failing, send Paid the request ID".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verb_summary_puts_common_verbs_first() {
        let names: Vec<String> = ["update", "zap", "list", "archive"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(verb_summary(&names, 52), "list · update · archive · zap");
        assert_eq!(verb_summary(&names, 16), "list · +3");
    }

    #[test]
    fn styles_nest_like_chalk() {
        let theme = Theme::new(true);
        assert_eq!(
            theme.heading("A"),
            "\x1b[38;2;178;230;89m\x1b[1mA\x1b[22m\x1b[39m"
        );
        assert_eq!(strip_color(&theme.heading("A\nB")), "A\nB");
        assert_eq!(Theme::new(false).heading("A"), "A");
    }
}
