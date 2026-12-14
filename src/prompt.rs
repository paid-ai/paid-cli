use std::io::{IsTerminal, Read, Write};

use anyhow::{Result, bail};

use crate::ui::{Stream, Theme, color_enabled};

pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

pub fn stdin_is_tty() -> bool {
    std::io::stdin().is_terminal()
}

pub fn theme() -> Theme {
    Theme::new(color_enabled(Stream::Stdout))
}

pub fn rail_line(message: &str) -> String {
    let theme = theme();
    if message.is_empty() {
        theme.green("│")
    } else {
        format!("{} {message}", theme.green("│"))
    }
}

pub fn active_rail_line(message: &str) -> String {
    format!("{} {message}", theme().lime("●"))
}

pub fn step_header(label: &str) -> String {
    let theme = theme();
    format!("{} {}", theme.lime("◇"), theme.bold(label))
}

struct RawMode {
    #[cfg(unix)]
    saved: libc::termios,
}

impl RawMode {
    #[cfg(unix)]
    fn enter() -> Option<RawMode> {
        unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut saved) != 0 {
                return None;
            }
            let mut raw = saved;
            raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
            raw.c_oflag |= libc::ONLCR;
            raw.c_cflag |= libc::CS8;
            raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(0, libc::TCSADRAIN, &raw) != 0 {
                return None;
            }
            Some(RawMode { saved })
        }
    }

    #[cfg(not(unix))]
    fn enter() -> Option<RawMode> {
        None
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::tcsetattr(0, libc::TCSADRAIN, &self.saved);
        }
    }
}

enum Key {
    CtrlC,
    Enter,
    Up,
    Down,
    Space,
    Other,
}

fn read_key() -> Key {
    let mut buffer = [0u8; 16];
    let read = std::io::stdin().read(&mut buffer).unwrap_or(0);
    match &buffer[..read] {
        [] | [3] => Key::CtrlC,
        b"\r" | b"\n" => Key::Enter,
        b"\x1b[A" | b"k" => Key::Up,
        b"\x1b[B" | b"j" => Key::Down,
        b" " => Key::Space,
        _ => Key::Other,
    }
}

fn instruction(label: &str, hint: &str) -> String {
    let theme = theme();
    format!("{} {}", theme.lime(&theme.bold(label)), theme.muted(hint))
}

fn render(lines: &[String], rendered: &mut usize) {
    let mut out = std::io::stdout();
    if *rendered > 0 {
        let _ = write!(out, "\x1b[{}A\r", *rendered - 1);
    }
    let text: Vec<String> = lines
        .iter()
        .map(|line| format!("\r\x1b[2K{line}"))
        .collect();
    let _ = write!(out, "{}", text.join("\n"));
    let _ = out.flush();
    *rendered = lines.len();
}

pub fn select_option(label: &str, options: &[String]) -> Result<String> {
    let Some(raw) = RawMode::enter() else {
        return select_by_number(label, options).map(|index| options[index].clone());
    };
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b[?25l");
    let mut index = 0usize;
    let mut rendered = 0usize;
    let lines = |index: usize| -> Vec<String> {
        std::iter::once(active_rail_line(&instruction(
            label,
            "(use up/down arrows, press Enter)",
        )))
        .chain(options.iter().enumerate().map(|(i, option)| {
            rail_line(&format!("{} {option}", if i == index { ">" } else { " " }))
        }))
        .collect()
    };
    render(&lines(index), &mut rendered);
    let result = loop {
        match read_key() {
            Key::CtrlC => break Err(anyhow::anyhow!("Selection cancelled.")),
            Key::Enter => break Ok(options.get(index).cloned().unwrap_or_default()),
            Key::Up => index = (index + options.len() - 1) % options.len(),
            Key::Down => index = (index + 1) % options.len(),
            _ => continue,
        }
        render(&lines(index), &mut rendered);
    };
    drop(raw);
    let _ = writeln!(out, "\x1b[?25h");
    let _ = out.flush();
    result
}

pub fn select_multiple(label: &str, options: &[String], skip: &str) -> Result<Vec<String>> {
    let skip_index = options.iter().position(|o| o == skip);
    let Some(raw) = RawMode::enter() else {
        let picked = select_by_number(label, options)?;
        return Ok(if Some(picked) == skip_index {
            Vec::new()
        } else {
            vec![options[picked].clone()]
        });
    };
    let mut selected: Vec<bool> = (0..options.len()).map(|i| Some(i) != skip_index).collect();
    if !selected.iter().any(|s| *s)
        && let Some(skip) = skip_index
    {
        selected[skip] = true;
    }
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b[?25l");
    let mut index = 0usize;
    let mut rendered = 0usize;
    let lines = |index: usize, selected: &[bool]| -> Vec<String> {
        std::iter::once(active_rail_line(&instruction(
            label,
            "(use up/down arrows, Space to select, press Enter)",
        )))
        .chain(options.iter().enumerate().map(|(i, option)| {
            let cursor = if i == index { ">" } else { " " };
            let checkbox = if selected[i] { "[x]" } else { "[ ]" };
            rail_line(&format!("{cursor} {checkbox} {option}"))
        }))
        .collect()
    };
    render(&lines(index, &selected), &mut rendered);
    let result = loop {
        match read_key() {
            Key::CtrlC => break Err(anyhow::anyhow!("Selection cancelled.")),
            Key::Enter => {
                break Ok(options
                    .iter()
                    .zip(&selected)
                    .filter(|(_, on)| **on)
                    .map(|(option, _)| option.clone())
                    .collect());
            }
            Key::Space => {
                if Some(index) == skip_index {
                    selected.iter_mut().for_each(|s| *s = false);
                    selected[index] = true;
                } else {
                    if let Some(skip) = skip_index {
                        selected[skip] = false;
                    }
                    selected[index] = !selected[index];
                }
            }
            Key::Up => index = (index + options.len() - 1) % options.len(),
            Key::Down => index = (index + 1) % options.len(),
            Key::Other => continue,
        }
        render(&lines(index, &selected), &mut rendered);
    };
    drop(raw);
    let _ = writeln!(out, "\x1b[?25h");
    let _ = out.flush();
    result
}

fn select_by_number(label: &str, options: &[String]) -> Result<usize> {
    println!(
        "{}",
        active_rail_line(&instruction(label, "(type a number, press Enter)"))
    );
    for (index, option) in options.iter().enumerate() {
        println!("{}", rail_line(&format!("{}. {option}", index + 1)));
    }
    let answer = ask(&rail_line("> "))?;
    match answer.trim().parse::<usize>() {
        Ok(n) if (1..=options.len()).contains(&n) => Ok(n - 1),
        _ => Ok(0),
    }
}

fn ask(label: &str) -> Result<String> {
    let mut out = std::io::stdout();
    write!(out, "{label}")?;
    out.flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line)
}

pub fn prompt(label: &str, required_message: &str) -> Result<String> {
    let theme = theme();
    let answer = ask(&active_rail_line(&theme.lime(&theme.bold(label))))?;
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        bail!("{required_message}");
    }
    Ok(trimmed.to_string())
}

pub fn can_open_browser() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("SSH_CONNECTION") || set("SSH_TTY") {
        return false;
    }
    if cfg!(any(target_os = "macos", windows)) {
        return true;
    }
    set("DISPLAY") || set("WAYLAND_DISPLAY")
}

pub fn open_browser_if_allowed(url: &str) -> bool {
    if std::env::var_os("PAID_NO_BROWSER").is_some_and(|v| !v.is_empty()) || !can_open_browser() {
        return false;
    }
    open_browser(url);
    true
}

fn open_browser(url: &str) {
    let (command, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else {
        ("xdg-open", vec![url])
    };
    let _ = std::process::Command::new(command)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub fn copy_to_clipboard(text: &str) -> Result<()> {
    let commands: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    let mut errors = Vec::new();
    for (command, args) in commands {
        match copy_with(command, args, text) {
            Ok(()) => return Ok(()),
            Err(error) => errors.push(error),
        }
    }
    bail!(
        "{}",
        format!("No clipboard command succeeded. {}", errors.join(" ")).trim()
    )
}

fn copy_with(command: &str, args: &[&str], text: &str) -> std::result::Result<(), String> {
    let mut child = std::process::Command::new(command)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("spawn {command} ENOENT"),
            _ => error.to_string(),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| format!("{command} stdin error: {error}"))?;
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let code = output
        .status
        .code()
        .map_or("unknown".to_string(), |c| c.to_string());
    Err(format!(
        "{command} exited with code {code}{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}
