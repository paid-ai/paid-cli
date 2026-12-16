mod account;
mod body;
mod command;
mod config;
mod help;
mod init;
mod json;
mod manifest;
mod oauth;
mod ops;
mod pretty;
mod prompt;
mod region;
mod request;
mod schema_help;
mod spec;
mod tail;
mod tree;
mod ui;
mod update;

use std::io::Write;
use std::process::ExitCode;

use anyhow::{Result, anyhow, bail};
use serde_json::Value;

use crate::command::{ArgValue, Outcome, Value as OptValue, Values, at};
use crate::config::Globals;
use crate::ops::OperationManifest;
use crate::request::ApiError;
use crate::tree::{Action, Api, PaidCmd};
use crate::ui::{Stream, Theme, color_enabled};

const VERSION: &str = env!("PAID_CLI_VERSION");

fn main() -> ExitCode {
    if std::env::var_os(update::BACKGROUND_CHECK).is_some() {
        update::check_in_background();
        return ExitCode::SUCCESS;
    }
    let manifest = match manifest::load() {
        Ok(manifest) => manifest,
        Err(error) => return fail(&error, &Globals::default(), None),
    };
    if std::env::var_os("PAID_CLI_PRINT_OPERATIONS").is_some() {
        println!("{}", serde_json::to_string(&manifest).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    let root = tree::build(&manifest);
    let argv: Vec<String> = std::env::args().skip(1).collect();

    match command::parse(&root, argv) {
        Outcome::Version => {
            println!("{VERSION}");
            ExitCode::SUCCESS
        }
        Outcome::Error(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
        Outcome::Thrown(message) => fail(&anyhow!(message), &Globals::default(), None),
        Outcome::Help { path, error } => {
            print_help(&root, &manifest, &path, error);
            if error {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Outcome::Run { path, values, args } => {
            let globals = globals(&values[0]);
            let cmd = at(&root, &path);
            let mut group = None;
            let code = match run(&manifest, cmd, &path, &values, args, &globals, &mut group) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => fail(&error, &globals, group.as_deref()),
            };
            if !matches!(cmd.action, Some(Action::Update)) {
                update::notify(globals.json);
            }
            code
        }
    }
}

fn print_help(root: &PaidCmd, manifest: &OperationManifest, path: &[usize], error: bool) {
    let stream = if error {
        Stream::Stderr
    } else {
        Stream::Stdout
    };
    let cmd = at(root, path);
    let footer_op = match &cmd.after_help {
        command::AfterHelp::Body(api, index) => {
            let api = if api == "v1" { Api::V1 } else { Api::Legacy };
            Some(tree::operation(manifest, api, *index))
        }
        _ => None,
    };
    let root_footer = |theme: &Theme| tree::root_footer(theme);
    let body_footer = |theme: &Theme| tree::body_footer(footer_op.unwrap(), theme);
    let footer: Option<&dyn Fn(&Theme) -> String> = match cmd.after_help {
        command::AfterHelp::Root => Some(&root_footer),
        command::AfterHelp::Body(..) => Some(&body_footer),
        command::AfterHelp::None => None,
    };
    let context = help::HelpContext {
        width: stream.columns().unwrap_or(80),
        theme: Theme::new(color_enabled(Stream::Stdout) && color_enabled(stream)),
        footer,
    };
    let text = help::format_help(root, path, &context);
    match stream {
        Stream::Stdout => {
            let _ = std::io::stdout().write_all(text.as_bytes());
        }
        Stream::Stderr => {
            let _ = std::io::stderr().write_all(text.as_bytes());
        }
    }
}

fn globals(values: &Values) -> Globals {
    let text = |key: &str| {
        values
            .get(key)
            .and_then(OptValue::as_str)
            .map(str::to_string)
    };
    Globals {
        api_key: text("apiKey"),
        api_version: text("apiVersion"),
        legacy_base_url: text("legacyBaseUrl"),
        base_url: text("baseUrl"),
        beta: match values.get("beta") {
            Some(OptValue::List(items)) => items.clone(),
            _ => Vec::new(),
        },
        env: text("env"),
        json: values.contains_key("json"),
        org: text("org"),
        pretty: values.contains_key("pretty"),
        region: text("region"),
        timeout_ms: text("timeoutMs").and_then(|t| parse_int(&t)),
    }
}

pub fn parse_int(value: &str) -> Option<u64> {
    let digits: String = value
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn fail(error: &anyhow::Error, globals: &Globals, group: Option<&str>) -> ExitCode {
    if error.downcast_ref::<account::QuietFailure>().is_some() {
        return ExitCode::FAILURE;
    }
    let human = ui::wants_human(globals.json, Stream::Stderr);
    let theme = Theme::new(color_enabled(Stream::Stderr));
    if let Some(api) = error.downcast_ref::<ApiError>() {
        if human {
            eprintln!(
                "{}",
                ui::render_api_failure(
                    api.status,
                    &api.response,
                    api.request_id.as_deref(),
                    group,
                    &theme
                )
            );
        } else {
            eprintln!("{api}");
            match &api.response {
                Value::String(text) => println!("{text}"),
                other => println!("{}", json::pretty(other, None)),
            }
        }
        return ExitCode::FAILURE;
    }
    let message = format!("{error}");
    if human {
        eprintln!("{}", ui::render_problem(&message, &theme));
    } else {
        eprintln!("Error: {message}");
    }
    ExitCode::FAILURE
}

fn run(
    manifest: &OperationManifest,
    cmd: &PaidCmd,
    path: &[usize],
    values: &[Values],
    args: Vec<Option<ArgValue>>,
    globals: &Globals,
    group: &mut Option<String>,
) -> Result<()> {
    let leaf = values.last().cloned().unwrap_or_default();
    match cmd.action.as_ref().expect("a command with an action") {
        Action::Op {
            api,
            index,
            deprecated_alias,
        } => {
            let op = tree::operation(manifest, *api, *index);
            if let Some(alias) = deprecated_alias {
                eprintln!(
                    "Deprecated: \"paid {alias}\" is now \"paid {}\". The old name will be removed in the next release.",
                    op.invocation_name()
                );
            }
            let _ = path;
            run_operation(manifest, op, leaf, args, globals, group)
        }
        Action::Describe => {
            let words = match args.into_iter().next().flatten() {
                Some(ArgValue::Many(words)) => words,
                Some(ArgValue::One(word)) => vec![word],
                None => Vec::new(),
            };
            let op = tree::find_operation(manifest, &words).ok_or_else(|| {
                anyhow!(
                    "Unknown generated command \"{}\". Run \"paid --help\" to see available command groups.",
                    words.join(" ")
                )
            })?;
            println!("{}", schema_help::format_operation_describe(op));
            Ok(())
        }
        Action::Profile => show_profile(manifest, globals),
        Action::ProfileSwitch => {
            let name = first_arg(args).unwrap_or_default();
            let environment = config::switch_active_environment(&name)?;
            let env_type =
                config::string_field(Some(&environment), "type").unwrap_or("type not set");
            let theme = Theme::new(color_enabled(Stream::Stdout));
            println!(
                "Active profile: {}",
                theme.green(&format!("{name} ({env_type})"))
            );
            Ok(())
        }
        Action::Login => {
            let interactive = leaf.get("interactive") == Some(&OptValue::Bool(true));
            if interactive || globals.api_key.is_some() {
                init::login_with_api_key(globals, manifest, &init::InitOptions::from_values(&leaf))
            } else {
                let device = leaf.get("device") == Some(&OptValue::Bool(true));
                account::login(globals, manifest, device)
            }
        }
        Action::Init => {
            init::login_with_api_key(globals, manifest, &init::InitOptions::from_values(&leaf))
        }
        Action::LoginList => account::login_list(globals),
        Action::Switch => account::switch(globals, first_arg(args).as_deref()),
        Action::Whoami => account::whoami(globals, manifest),
        Action::Logout => account::logout(globals),
        Action::Update => update::run(leaf.contains_key("check")),
        Action::RequestLogsTail => tail::run(manifest, &leaf, globals),
    }
}

fn run_operation(
    manifest: &OperationManifest,
    op: &ops::CliOperation,
    mut values: Values,
    args: Vec<Option<ArgValue>>,
    globals: &Globals,
    group: &mut Option<String>,
) -> Result<()> {
    let positional = tree::positional_parameter(op);
    let mut args = args.into_iter();
    let mut positional_value = if positional.is_some() {
        match args.next().flatten() {
            Some(ArgValue::One(value)) => Some(value),
            _ => None,
        }
    } else {
        None
    };
    let mut body_args = if op.has_json_body {
        match args.next().flatten() {
            Some(ArgValue::Many(items)) => items,
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let missing: Vec<&ops::CliParameter> = tree::cli_parameters(op)
        .into_iter()
        .filter(|p| {
            p.required
                && !(positional.is_some_and(|pos| std::ptr::eq(pos, *p))
                    && positional_value.is_some())
                && request::operation_value(&values, p).is_none()
        })
        .collect();
    if !missing.is_empty() {
        let is_positional =
            |p: &ops::CliParameter| positional.is_some_and(|pos| std::ptr::eq(pos, p));
        let named = |p: &ops::CliParameter| {
            if is_positional(p) {
                format!("<{}>", body::flag_name(&p.name))
            } else {
                format!("--{}", body::flag_name(&p.name))
            }
        };
        let usage: Vec<String> = missing
            .iter()
            .map(|p| {
                if is_positional(p) {
                    named(p)
                } else {
                    format!("{} <{}>", named(p), p.name)
                }
            })
            .collect();
        let name = op.invocation_name();
        bail!(
            "Missing {}\n  paid {name} {}\n  paid {name} --help shows every option",
            missing
                .iter()
                .map(|p| named(p))
                .collect::<Vec<_>>()
                .join(", "),
            usage.join(" ")
        );
    }

    if let (Some(_), Some(value)) = (positional, &positional_value)
        && op.has_json_body
        && value.contains('=')
    {
        body_args.insert(0, value.clone());
        positional_value = None;
    }
    if let (Some(parameter), Some(value)) = (positional, positional_value) {
        if let Some(flagged) = request::operation_value(&values, parameter) {
            let flagged = flagged.to_js_string();
            if flagged != value {
                bail!(
                    "Two values for {}: \"{value}\" and --{} \"{flagged}\". Give one.",
                    parameter.name,
                    body::flag_name(&parameter.name)
                );
            }
        }
        values.insert(parameter.name.clone(), OptValue::Str(value));
    }

    let invocation = op.invocation_name();
    let words: Vec<&str> = invocation.split(' ').collect();
    *group = Some(words[..words.len() - 1].join(" "));
    let flags = body::field_flags_for(op);
    let body = request::read_request_body(op, &values, &body_args, &flags)?;
    let idempotency_key = values
        .get("idempotencyKey")
        .and_then(OptValue::as_str)
        .map(str::to_string);
    let built = build_operation_request(
        manifest,
        op,
        &values,
        body.as_ref(),
        idempotency_key,
        globals,
    )?;
    let spinner = ui::Spinner::start(&op.summary);
    let result = request::execute(built, globals.timeout_ms.unwrap_or(30_000));
    spinner.stop();
    let result = result?;

    if globals.pretty {
        let width = Stream::Stdout
            .columns()
            .or_else(|| {
                std::env::var("COLUMNS")
                    .ok()
                    .and_then(|c| c.trim().parse().ok())
                    .filter(|c| *c > 0)
            })
            .unwrap_or(100);
        let theme = Theme::new(color_enabled(Stream::Stdout));
        println!(
            "{}",
            pretty::render_result(&result, width, &theme, group.as_deref())
        );
        return Ok(());
    }
    let theme = Theme::new(color_enabled(Stream::Stdout) && !globals.json);
    match &result {
        Value::String(text) => println!("{text}"),
        other => println!("{}", json::pretty(other, theme.enabled.then_some(&theme))),
    }
    Ok(())
}

pub(crate) fn build_operation_request(
    manifest: &OperationManifest,
    op: &ops::CliOperation,
    values: &Values,
    body: Option<&Value>,
    idempotency_key: Option<String>,
    globals: &Globals,
) -> Result<request::BuiltRequest> {
    let auth = config::resolve_auth(
        globals,
        &manifest.legacy.default_base_url,
        &manifest.v1.default_base_url,
    )?;
    let base_url = if op.is_v1() {
        &auth.base_url
    } else {
        &auth.legacy_base_url
    };
    let dated = request::Dated {
        path_prefix: &manifest.v1.path_prefix,
        spec_version: &manifest.v1.version,
        api_version: globals.api_version.as_deref(),
        betas: &globals.beta,
        idempotency_key,
    };
    request::build_request(
        op,
        values,
        &request::RequestAuth {
            api_key: &auth.api_key,
            base_url,
            organization_id: auth.organization_id.as_deref(),
        },
        body,
        op.is_v1().then_some(&dated),
    )
}

fn show_profile(manifest: &OperationManifest, globals: &Globals) -> Result<()> {
    let theme = Theme::new(color_enabled(Stream::Stdout));
    let config = config::Config::load()?;
    let selected = config.selected_environment_name(globals.env.as_deref());
    let environment = selected
        .as_deref()
        .and_then(|name| config.environment(name));
    let env_value = |name: &str, ty: &str| theme.green(&format!("{name} ({ty})"));
    let type_of = |env: Option<&serde_json::Map<String, Value>>| {
        config::string_field(env, "type")
            .unwrap_or("type not set")
            .to_string()
    };

    let Some(selected) = selected else {
        println!(
            "{}",
            theme.muted("No active Paid environment profile configured.")
        );
        println!(
            "{}",
            theme.lime("Run `paid login`, or `paid login -i --env production --env-type Production` for an API key.")
        );
        return Ok(());
    };
    if environment.is_none() {
        bail!(
            "Unknown Paid environment profile \"{selected}\". Run \"paid profile\" to see saved profiles."
        );
    }
    println!(
        "Active profile: {}",
        env_value(&selected, &type_of(environment))
    );
    let regions = config::regions(globals, environment)?;
    if let Some(region) = regions.active() {
        println!("Region: {}", theme.green(&region.label));
    }
    let base = config::resolve_base_url(
        globals.base_url.as_deref(),
        Some(&manifest.v1.default_base_url),
        environment,
        &regions,
    );
    println!(
        "Base URL: {}",
        theme.underline(&format!("{base}{}", manifest.v1.path_prefix))
    );
    let legacy = config::selected_legacy_base_url(
        globals.legacy_base_url.as_deref(),
        Some(&manifest.legacy.default_base_url),
        environment,
        &regions,
    );
    println!("Legacy base URL: {}", theme.underline(&legacy));
    let signed_in = config::sign_ins(environment);
    if signed_in.len() > 1 {
        for (key, login) in signed_in {
            let label = region::find(&key).map_or(key.clone(), |r| r.label);
            let email = login.get("email").and_then(Value::as_str).unwrap_or("");
            println!("Signed in to {label}: {}", theme.muted(email));
        }
    }

    let profiles = config.environments();
    if profiles.is_empty() {
        return Ok(());
    }
    println!();
    println!("{}", theme.heading("Saved profiles:"));
    for (name, profile) in profiles {
        let marker = if *name == selected {
            theme.lime("*")
        } else {
            " ".to_string()
        };
        let endpoint = config::string_field(Some(profile), "endpoint")
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|e| format!(" {}", theme.underline(e)))
            .unwrap_or_default();
        println!(
            "{marker} {}{endpoint}",
            env_value(name, &type_of(Some(profile)))
        );
    }
    Ok(())
}

fn first_arg(args: Vec<Option<ArgValue>>) -> Option<String> {
    match args.into_iter().next().flatten() {
        Some(ArgValue::One(value)) => Some(value),
        Some(ArgValue::Many(values)) => values.into_iter().next(),
        None => None,
    }
}
