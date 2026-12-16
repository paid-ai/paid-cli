use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::command::{Value as OptValue, Values};
use crate::config::{self, Globals, ProfileUrls};
use crate::ops::OperationManifest;
use crate::prompt::{self, rail_line, step_header, theme};

const API_KEYS_PATH: &str = "/developers/api-keys";
const DEFAULT_DASHBOARD_URL: &str = "https://app.paid.ai";
const SKILL_REPOSITORY: &str = "https://github.com/paid-ai/skills.git";
const SKILL_NAME: &str = "paid-cli";
const SKIP: &str = "Skip";

pub struct InitOptions {
    pub env_type: Option<String>,
    pub install_agent_skill: bool,
    pub skip_agent_skill: bool,
    pub copy_setup_prompt: bool,
    pub skip_setup_prompt: bool,
}

impl InitOptions {
    pub fn from_values(values: &Values) -> InitOptions {
        let flag = |key: &str| values.get(key) == Some(&OptValue::Bool(true));
        InitOptions {
            env_type: values
                .get("envType")
                .and_then(OptValue::as_str)
                .map(str::to_string),
            install_agent_skill: flag("installAgentSkill"),
            skip_agent_skill: flag("skipAgentSkill"),
            copy_setup_prompt: flag("copySetupPrompt"),
            skip_setup_prompt: flag("skipSetupPrompt"),
        }
    }
}

const WORDMARK: [&str; 6] = [
    "██████╗  █████╗ ██╗██████╗ ",
    "██╔══██╗██╔══██╗██║██╔══██╗",
    "██████╔╝███████║██║██║  ██║",
    "██╔═══╝ ██╔══██║██║██║  ██║",
    "██║     ██║  ██║██║██████╔╝",
    "╚═╝     ╚═╝  ╚═╝╚═╝╚═════╝ ",
];

fn banner() -> String {
    let theme = theme();
    std::iter::once(String::new())
        .chain(WORDMARK.iter().map(|line| theme.lime(&theme.bold(line))))
        .chain(std::iter::once(String::new()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn environment_value(name: &str, env_type: &str) -> String {
    theme().green(&format!("{name} ({env_type})"))
}

pub fn login_with_api_key(
    globals: &Globals,
    manifest: &OperationManifest,
    options: &InitOptions,
) -> Result<()> {
    let paint = theme();
    println!("{}", banner());
    println!("{}", step_header("Paid CLI"));
    println!(
        "{}",
        rail_line(&paint.green(
            "The monetization platform for AI agents. Design pricing, track costs, and show value."
        ))
    );

    let env_name = config::trimmed(globals.env.as_deref())
        .unwrap_or_else(|| config::DEFAULT_ENVIRONMENT_NAME.into());
    let env_type = match config::trimmed(options.env_type.as_deref()) {
        Some(env_type) => env_type,
        None if prompt::stdin_is_tty() => prompt_environment_type()?,
        None => config::DEFAULT_ENVIRONMENT_TYPE.to_string(),
    };
    println!(
        "{}",
        rail_line(&format!(
            "Environment: {}",
            environment_value(&env_name, &env_type)
        ))
    );

    let region = crate::region::requested(globals.region.as_deref())?;
    let api_keys_url = format!(
        "{}{API_KEYS_PATH}",
        region
            .as_ref()
            .map_or(DEFAULT_DASHBOARD_URL, |r| r.dashboard_url.as_str())
    );
    let api_key = match config::trimmed(globals.api_key.as_deref()) {
        Some(key) => key,
        None => {
            println!("{}", rail_line(""));
            println!("{}", step_header("API key"));
            println!(
                "{}",
                rail_line(&format!("API keys: {}", paint.underline(&api_keys_url)))
            );
            println!(
                "{}",
                rail_line(&paint.muted(
                    "No key? \"paid login\" without -i signs you in as yourself, for the organizations you choose."
                ))
            );
            prompt::open_browser_if_allowed(&api_keys_url);
            prompt::prompt("Paste your Paid API key: ", "A Paid API key is required.")?
        }
    };

    config::write_api_key_config(
        &api_key,
        &ProfileUrls {
            legacy_base_url: globals.legacy_base_url.as_deref(),
            base_url: globals.base_url.as_deref(),
            env: globals.env.as_deref(),
            env_type: Some(&env_type),
            region: region.as_ref(),
        },
    )?;
    let with_env = Globals {
        env: Some(env_name.clone()),
        ..globals.clone()
    };
    let auth = config::resolve_auth(
        &with_env,
        &manifest.legacy.default_base_url,
        &manifest.v1.default_base_url,
    )?;

    maybe_install_agent_skill(options)?;
    maybe_copy_setup_prompt(options, &env_name, &env_type, &auth.legacy_base_url)?;
    println!("{}", rail_line(""));
    println!("{}", step_header("Ready"));
    println!(
        "{}",
        rail_line(&paint.lime("Run \"paid --help\" to see available commands."))
    );
    Ok(())
}

fn prompt_environment_type() -> Result<String> {
    println!("{}", rail_line(""));
    println!("{}", step_header("Environment"));
    let sandbox = "Sandbox (recommended)";
    let options: Vec<String> = [sandbox, "Production", "Custom"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let selected = prompt::select_option("Select environment", &options)?;
    if selected == "Custom" {
        return prompt::prompt(
            "Enter custom environment label: ",
            "A custom environment label is required.",
        );
    }
    Ok(if selected == sandbox {
        "Sandbox".to_string()
    } else {
        selected
    })
}

fn skill_targets() -> Vec<(&'static str, PathBuf)> {
    let project = std::env::current_dir().unwrap_or_default();
    vec![
        (
            "Cursor, Codex, and compatible agents",
            project.join(".agents").join("skills"),
        ),
        ("Claude Code", project.join(".claude").join("skills")),
    ]
}

fn maybe_install_agent_skill(options: &InitOptions) -> Result<()> {
    if options.skip_agent_skill {
        return Ok(());
    }
    let requested = options.install_agent_skill;
    let agents: Vec<String> = if requested {
        skill_targets()
            .iter()
            .map(|(agent, _)| agent.to_string())
            .collect()
    } else if prompt::stdin_is_tty() {
        println!("{}", rail_line(""));
        println!("{}", step_header("Agent skill"));
        let mut choices: Vec<String> = skill_targets()
            .iter()
            .map(|(agent, _)| agent.to_string())
            .collect();
        choices.push(SKIP.to_string());
        prompt::select_multiple(
            "Install the Paid skill for your coding agent",
            &choices,
            SKIP,
        )?
        .into_iter()
        .filter(|choice| choice != SKIP)
        .collect()
    } else {
        Vec::new()
    };
    if agents.is_empty() {
        return Ok(());
    }
    println!("{}", rail_line("Installing Paid agent skill..."));
    match install_agent_skill(&agents) {
        Ok(count) => {
            let noun = if count == 1 {
                "project skill directory"
            } else {
                "project skill directories"
            };
            println!(
                "{}",
                rail_line(&format!("Paid agent skill installed in {count} {noun}."))
            );
            Ok(())
        }
        Err(error) if !requested => {
            eprintln!(
                "{}",
                rail_line(&format!("Could not install Paid agent skill: {error}"))
            );
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn install_agent_skill(agents: &[String]) -> Result<usize> {
    let targets: Vec<(&str, PathBuf)> = skill_targets()
        .into_iter()
        .filter(|(agent, _)| agents.iter().any(|a| a == agent))
        .collect();
    if targets.is_empty() {
        return Ok(0);
    }
    let checkout = std::env::temp_dir().join(format!("paid-agent-skills-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<usize> {
        let status = std::process::Command::new("git")
            .args(["clone", "--depth", "1", SKILL_REPOSITORY])
            .arg(&checkout)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => anyhow::anyhow!("spawn git ENOENT"),
                _ => error.into(),
            })?;
        if !status.success() {
            let code = status
                .code()
                .map_or("unknown".to_string(), |c| c.to_string());
            bail!("git clone exited with code {code}");
        }
        let skills = checkout.join("skills");
        let source = skills.join(SKILL_NAME);
        if !source.join("SKILL.md").is_file() {
            bail!(
                "Paid agent skill \"{SKILL_NAME}\" not found in {}",
                skills.display()
            );
        }
        for (_, directory) in &targets {
            let destination = directory.join(SKILL_NAME);
            std::fs::create_dir_all(directory)?;
            let _ = std::fs::remove_dir_all(&destination);
            copy_dir(&source, &destination)?;
        }
        Ok(targets.len())
    })();
    let _ = std::fs::remove_dir_all(&checkout);
    result
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn maybe_copy_setup_prompt(
    options: &InitOptions,
    env_name: &str,
    env_type: &str,
    base_url: &str,
) -> Result<()> {
    if options.skip_setup_prompt {
        return Ok(());
    }
    let requested = options.copy_setup_prompt;
    let copy = requested || (prompt::stdin_is_tty() && prompt_setup_prompt_copy()?);
    if !copy {
        return Ok(());
    }
    if requested {
        print_setup_prompt_header();
    }
    println!("{}", rail_line("Copying setup prompt to clipboard..."));
    match prompt::copy_to_clipboard(&setup_prompt(env_name, env_type, base_url)) {
        Ok(()) => {
            println!("{}", rail_line("Setup prompt copied to clipboard."));
            Ok(())
        }
        Err(error) if !requested => {
            eprintln!(
                "{}",
                rail_line(&format!("Could not copy setup prompt: {error}"))
            );
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn prompt_setup_prompt_copy() -> Result<bool> {
    print_setup_prompt_header();
    let options = vec!["Copy prompt".to_string(), SKIP.to_string()];
    Ok(prompt::select_option("Copy setup prompt to clipboard", &options)? == "Copy prompt")
}

fn print_setup_prompt_header() {
    println!("{}", rail_line(""));
    println!("{}", step_header("Setup prompt"));
    println!(
        "{}",
        rail_line(
            "Copy a ready-to-paste prompt for your coding agent to set up Paid with the CLI."
        )
    );
}

pub fn setup_prompt(env_name: &str, env_type: &str, base_url: &str) -> String {
    format!(
        "# Set up Paid with the CLI

Use the Paid CLI as the source of truth while wiring this project to Paid. Prefer `paid`; if it is not on PATH, use `npx @paid-ai/cli`.

Tasks:
1. Run `paid profile` and confirm the active profile is `{env_name} ({env_type})` with API URL `{base_url}`. Use the existing CLI profile or `PAID_API_KEY`. Do not ask the user to paste secrets into chat, and do not commit secrets.
2. Inspect the project and identify the runtime, package manager, AI SDK or agent framework, and the code paths that deliver customer value.
3. Discover command shapes from the CLI before creating resources: run `paid --help`, `paid products --help`, `paid rate-cards --help`, `paid customers --help`, `paid events --help`, and any resource-specific `create --help` commands you need.
4. Create or verify the sandbox resources in Paid with the CLI. Use stable external IDs and record the IDs returned by Paid:
   - Products and pricing: first check whether a product already exists with `paid products list`, then use its rate cards (`paid rate-cards list --product <id>`) to determine which events to wire; if not, confirm the product to create, have the user multiselect the pricing models, and create them using the CLI.
   - Customers: create or verify a test customer such as `paid customers create --name \"Acme Test\" --external-id acme-test`.
   - Events and costs: create a small test payload with the app's customer attribution and product attribution, then send events with `paid events create-batch --file <file>` and costs with `paid legacy cost create-bulk --file <file>`.
   - Checkout or portals: if this app needs payment or customer portal flows, create the required Paid resources with the CLI and verify their returned URLs or IDs.
5. After every create or update, verify state through the CLI with the corresponding list/retrieve command, for example `paid products list`, `paid customers list`, `paid events list`, or a resource-specific retrieve command.
6. Install the appropriate Paid SDK for this project and add configuration so the app reads `PAID_API_KEY` from the local environment. Add only placeholders to example env files.
7. Wire Paid tracing, event, cost, checkout, or portal calls into the app using the CLI-created resource IDs or external IDs. Use stable event names and include customer and product attribution whenever they are known.
8. Run the narrowest relevant tests or local smoke test.
9. Summarize the CLI commands run, Paid resources created or verified, files changed, and concise manual test steps.
"
    )
}
