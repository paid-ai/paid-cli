use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VERSION;
use crate::ui::{Spinner, Stream, Theme, color_enabled, wants_human};

const REGISTRY: &str = "https://registry.npmjs.org";
const INSTALL_SH: &str = include_str!("../install/install.sh");
const DAY_SECONDS: u64 = 24 * 60 * 60;
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
pub const BACKGROUND_CHECK: &str = "PAID_CLI_CHECK_FOR_UPDATE";

#[derive(Debug, PartialEq)]
enum Install {
    Standalone { directory: PathBuf },
    NpmGlobal { prefix: PathBuf },
    Managed { command: &'static str },
    Development,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct CheckState {
    checked_at: u64,
    notified_at: u64,
    latest: Option<String>,
}

pub fn run(check_only: bool) -> Result<()> {
    let spinner = Spinner::start("Checking for a new version");
    let latest = fetch_latest();
    spinner.stop();
    let latest = latest?;
    save_latest(&latest);

    if !is_newer(&latest, VERSION) {
        println!("paid {VERSION} is up to date.");
        return Ok(());
    }
    let executable = current_executable()?;
    let install = detect_install(&executable);
    if check_only {
        println!("paid {latest} is available (you have {VERSION}). Run paid update.");
        return Ok(());
    }
    match install {
        Install::Development => {
            bail!(
                "{} is a development build, so paid update leaves it alone.",
                executable.display()
            )
        }
        Install::Managed { command } => {
            println!(
                "paid {latest} is available (you have {VERSION}). To update, run:\n  {command}"
            );
            return Ok(());
        }
        Install::Standalone { directory } => run_installer(&directory, &latest)?,
        Install::NpmGlobal { prefix } => run_npm(&prefix, &latest)?,
    }
    let installed = installed_version(&executable)?;
    if installed != latest {
        bail!(
            "The update finished, but {} is still {installed}, not {latest}.",
            executable.display()
        );
    }
    println!("Updated paid from {VERSION} to {installed}.");
    Ok(())
}

pub fn check_in_background() {
    if let Ok(latest) = fetch_latest() {
        save_latest(&latest);
    }
}

pub fn notify(json: bool) {
    let at_terminal = wants_human(json, Stream::Stdout) && wants_human(json, Stream::Stderr);
    if !at_terminal || is_set("CI") || is_set("PAID_NO_UPDATE_CHECK") {
        return;
    }
    let Ok(executable) = current_executable() else {
        return;
    };
    if detect_install(&executable) == Install::Development {
        return;
    }
    let now = now_seconds();
    let mut state = load_state();
    let newer = state
        .latest
        .clone()
        .filter(|latest| is_newer(latest, VERSION));
    let should_notify = newer.is_some() && is_due(state.notified_at, now);
    let should_check = is_due(state.checked_at, now);
    if !should_notify && !should_check {
        return;
    }
    if should_notify {
        state.notified_at = now;
    }
    if should_check {
        state.checked_at = now;
    }
    if save_state(&state).is_err() {
        return;
    }
    if let Some(latest) = newer.filter(|_| should_notify) {
        let theme = Theme::new(color_enabled(Stream::Stderr));
        eprintln!(
            "\n{} {}",
            theme.muted(&format!("paid {latest} is available (you have {VERSION}).")),
            theme.lime("Run paid update.")
        );
    }
    if should_check {
        spawn_background_check(&executable);
    }
}

fn spawn_background_check(executable: &Path) {
    let mut command = Command::new(executable);
    command
        .env(BACKGROUND_CHECK, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let _ = command.spawn();
}

fn run_installer(directory: &Path, latest: &str) -> Result<()> {
    let spinner = Spinner::start(&format!("Installing paid {latest}"));
    let output = Command::new("sh")
        .args(["-c", INSTALL_SH])
        .env("PAID_INSTALL_DIR", directory)
        .env("PAID_VERSION", latest)
        .env("PAID_NO_MODIFY_PATH", "1")
        .stdin(Stdio::null())
        .output();
    spinner.stop();
    let output = output.context("Couldn't run the installer")?;
    if !output.status.success() {
        bail!(
            "Couldn't update paid.\n{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn run_npm(prefix: &Path, latest: &str) -> Result<()> {
    let package = format!("@paid-ai/cli@{latest}");
    let by_hand = format!("npm install -g --prefix \"{}\" {package}", prefix.display());
    let status = Command::new("npm")
        .args(["install", "-g", "--prefix"])
        .arg(prefix)
        .arg(&package)
        .status()
        .map_err(|error| anyhow!("Couldn't run npm ({error}). To update, run:\n  {by_hand}"))?;
    if !status.success() {
        bail!("npm couldn't update paid. To try it yourself, run:\n  {by_hand}");
    }
    Ok(())
}

fn installed_version(executable: &Path) -> Result<String> {
    let output = Command::new(executable)
        .arg("--version")
        .output()
        .with_context(|| format!("{} doesn't run after the update", executable.display()))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn current_executable() -> Result<PathBuf> {
    let path = std::env::current_exe().context("Couldn't find where paid is installed")?;
    Ok(path.canonicalize().unwrap_or(path))
}

fn detect_install(executable: &Path) -> Install {
    let directory = executable.parent().unwrap_or(Path::new("."));
    let Some(modules) = executable
        .ancestors()
        .filter(|path| path.file_name().is_some_and(|name| name == "node_modules"))
        .last()
    else {
        return if is_cargo_output(directory) {
            Install::Development
        } else if cfg!(windows) {
            Install::Managed {
                command: "irm https://cli.paid.ai/install.ps1 | iex",
            }
        } else {
            Install::Standalone {
                directory: directory.to_path_buf(),
            }
        };
    };
    let within = |names: &[&str]| {
        modules
            .components()
            .any(|part| names.iter().any(|name| part.as_os_str() == *name))
    };
    let root = modules.parent().unwrap_or(Path::new("."));
    if within(&["_npx"]) {
        return Install::Managed {
            command: "npx @paid-ai/cli@latest",
        };
    }
    if within(&[".bun"]) {
        return Install::Managed {
            command: "bun add -g @paid-ai/cli@latest",
        };
    }
    if within(&["global"]) && within(&["pnpm", ".pnpm"]) {
        return Install::Managed {
            command: "pnpm add -g @paid-ai/cli@latest",
        };
    }
    if within(&["global"]) && within(&["yarn", ".yarn", "Yarn"]) {
        return Install::Managed {
            command: "yarn global add @paid-ai/cli@latest",
        };
    }
    if cfg!(windows) && root.file_name().is_some_and(|name| name == "npm") {
        return Install::Managed {
            command: "npm install -g @paid-ai/cli@latest",
        };
    }
    if root.file_name().is_some_and(|name| name == "lib")
        && !root.join("package.json").exists()
        && let Some(prefix) = root.parent()
    {
        return Install::NpmGlobal {
            prefix: prefix.to_path_buf(),
        };
    }
    Install::Managed {
        command: "npm install @paid-ai/cli@latest",
    }
}

fn is_cargo_output(directory: &Path) -> bool {
    directory
        .file_name()
        .is_some_and(|name| name == "release" || name == "debug")
        && directory
            .ancestors()
            .any(|path| path.file_name().is_some_and(|name| name == "target"))
}

fn fetch_latest() -> Result<String> {
    let registry = std::env::var("PAID_CLI_REGISTRY").unwrap_or_else(|_| REGISTRY.to_string());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(CHECK_TIMEOUT))
        .user_agent(concat!("paid-cli/", env!("PAID_CLI_VERSION")))
        .build()
        .into();
    let text = agent
        .get(format!("{registry}/-/package/@paid-ai%2fcli/dist-tags"))
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|error| anyhow!("Couldn't check for a new version.\n{error}"))?;
    serde_json::from_str::<Value>(&text)
        .ok()
        .as_ref()
        .and_then(|tags| tags.get("latest"))
        .and_then(Value::as_str)
        .filter(|latest| parse_version(latest).is_some())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Couldn't check for a new version.\nnpm's answer names no version."))
}

fn parse_version(version: &str) -> Option<([u64; 3], bool)> {
    let version = version.split('+').next()?;
    let (numbers, prerelease) = match version.split_once('-') {
        Some((numbers, _)) => (numbers, true),
        None => (version, false),
    };
    let parts = numbers
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((parts.try_into().ok()?, prerelease))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some((new, new_is_prerelease)), Some((old, old_is_prerelease))) => {
            new > old || (new == old && old_is_prerelease && !new_is_prerelease)
        }
        _ => false,
    }
}

fn is_due(last: u64, now: u64) -> bool {
    last > now || now - last >= DAY_SECONDS
}

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn state_path() -> PathBuf {
    crate::config::home_dir()
        .join(".paid")
        .join("update-check.json")
}

fn load_state() -> CheckState {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_latest(latest: &str) {
    let _ = save_state(&CheckState {
        checked_at: now_seconds(),
        latest: Some(latest.to_string()),
        ..load_state()
    });
}

fn save_state(state: &CheckState) -> Result<()> {
    let path = state_path();
    let staged = path.with_extension(format!("{}.tmp", std::process::id()));
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(&staged, serde_json::to_string(state)?)?;
    std::fs::rename(&staged, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_by_number() {
        assert!(is_newer("2.10.0", "2.9.9"));
        assert!(is_newer("3.0.0", "2.9.9"));
        assert!(is_newer("2.1.0", "2.1.0-beta.1"));
        assert!(!is_newer("2.1.0", "2.1.0"));
        assert!(!is_newer("2.1.0-beta.1", "2.1.0"));
        assert!(!is_newer("2.1.0", "3.0.0-beta.1"));
        assert!(!is_newer("latest", "2.1.0"));
    }

    #[test]
    fn checks_once_a_day_and_recovers_from_a_clock_set_back() {
        assert!(is_due(0, DAY_SECONDS));
        assert!(!is_due(100, 100 + DAY_SECONDS - 1));
        assert!(is_due(100, 100 + DAY_SECONDS));
        assert!(is_due(200, 100));
    }

    #[cfg(unix)]
    #[test]
    fn tells_how_it_was_installed() {
        let detect = |path: &str| detect_install(Path::new(path));
        let managed = |command| Install::Managed { command };
        let npm_global = |prefix: &str| Install::NpmGlobal {
            prefix: PathBuf::from(prefix),
        };
        assert_eq!(
            detect("/home/a/.paid/bin/paid"),
            Install::Standalone {
                directory: PathBuf::from("/home/a/.paid/bin")
            }
        );
        assert_eq!(
            detect("/w/apps/cli/target/release/paid"),
            Install::Development
        );
        assert_eq!(
            detect("/w/target/aarch64-apple-darwin/debug/paid"),
            Install::Development
        );
        assert_eq!(
            detect("/opt/homebrew/lib/node_modules/@paid-ai/cli/bin/paid"),
            npm_global("/opt/homebrew")
        );
        assert_eq!(
            detect(
                "/usr/local/lib/node_modules/@paid-ai/cli/node_modules/@paid-ai/cli-linux-x64/bin/paid"
            ),
            npm_global("/usr/local")
        );
        assert_eq!(
            detect("/home/a/.npm/_npx/1f/node_modules/@paid-ai/cli/bin/paid"),
            managed("npx @paid-ai/cli@latest")
        );
        assert_eq!(
            detect(
                "/home/a/.local/share/pnpm/global/5/.pnpm/@paid-ai+cli@2.1.0/node_modules/@paid-ai/cli/bin/paid"
            ),
            managed("pnpm add -g @paid-ai/cli@latest")
        );
        assert_eq!(
            detect("/home/a/.bun/install/global/node_modules/@paid-ai/cli/bin/paid"),
            managed("bun add -g @paid-ai/cli@latest")
        );
        assert_eq!(
            detect("/home/a/.config/yarn/global/node_modules/@paid-ai/cli/bin/paid"),
            managed("yarn global add @paid-ai/cli@latest")
        );
        assert_eq!(
            detect("/work/app/node_modules/@paid-ai/cli/bin/paid"),
            managed("npm install @paid-ai/cli@latest")
        );
    }
}
