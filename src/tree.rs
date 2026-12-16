use crate::body::{self, BodyFlag, Kind, dynamic_query_flag_name, flag_name, nested_data_paths};
use crate::command::{AfterHelp, Arg, Cmd, Opt};
use crate::json::js_join;
use crate::ops::{CliOperation, OperationManifest};
use crate::request::{is_dated_reserved_header, sends_idempotency_key};
use crate::schema_help::format_cli_notes;
use crate::ui::{Theme, verb_summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    V1,
    Legacy,
}

#[derive(Clone, Debug)]
pub enum Action {
    Op {
        api: Api,
        index: usize,
        deprecated_alias: Option<String>,
    },
    Login,
    LoginList,
    Switch,
    Whoami,
    Logout,
    Update,
    Init,
    Profile,
    ProfileSwitch,
    Describe,
    RequestLogsTail,
}

pub type PaidCmd = Cmd<Action>;

pub fn operation(manifest: &OperationManifest, api: Api, index: usize) -> &CliOperation {
    match api {
        Api::V1 => &manifest.v1.operations[index],
        Api::Legacy => &manifest.legacy.operations[index],
    }
}

fn command(name: &str, description: &str) -> PaidCmd {
    let mut cmd = Cmd::new(name);
    cmd.description = description.to_string();
    cmd
}

fn grouped(mut cmd: PaidCmd, group: &str) -> PaidCmd {
    cmd.help_group = Some(group.to_string());
    cmd
}

fn with_api_key_options(cmd: &mut PaidCmd) {
    let group = Some("With an API key (-i):");
    for (flags, description) in [
        (
            "--env-type <type>",
            "Label the profile: Production, Sandbox, or your own",
        ),
        (
            "--install-agent-skill",
            "Install the Paid agent skill afterwards",
        ),
        ("--skip-agent-skill", "Don't offer the agent skill"),
        (
            "--copy-setup-prompt",
            "Copy a coding-agent setup prompt afterwards",
        ),
        ("--skip-setup-prompt", "Don't offer the setup prompt"),
    ] {
        cmd.options.push(Opt::new(flags, description).group(group));
    }
}

pub fn build(manifest: &OperationManifest) -> PaidCmd {
    let mut root = command("paid", "");
    root.usage = Some("<command> [options]".to_string());
    for (flags, description) in [
        (
            "-p, --pretty",
            "Show results as tables and fields instead of JSON",
        ),
        ("--json", "Plain JSON, errors included, with no colour"),
        (
            "--org <id>",
            "Organization to act in when signed in (or PAID_ORG)",
        ),
        (
            "--api-key <key>",
            "Use this API key instead of the saved sign-in",
        ),
        (
            "--base-url <url>",
            "Paid API host, e.g. https://api.paid.ai (the CLI adds /v1)",
        ),
        (
            "--legacy-base-url <url>",
            "Legacy Paid API base URL, for paid legacy commands (api/v2)",
        ),
        (
            "--api-version <date>",
            "Paid-Version for /v1 commands. Defaults to PAID_API_VERSION, then the version this CLI was built for",
        ),
    ] {
        root.options.push(Opt::new(flags, description));
    }
    root.options.push(
        Opt::new(
            "--beta <name=vN>",
            "Add a beta to a /v1 request (Paid-Beta), e.g. meters=v1 from \"paid betas list\". Beta commands send their own. Repeatable",
        )
        .repeatable(),
    );
    root.options.push(Opt::new(
        "--env <name>",
        "Environment profile, e.g. sandbox or production",
    ));
    let mut region = Opt::new(
        "--region <region>",
        "Paid region: us or eu (or PAID_REGION). Defaults to your organization's",
    );
    region.validate = Some(|value| {
        crate::region::parse(value)
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    root.options.push(region);
    let mut timeout = Opt::new("--timeout-ms <ms>", "HTTP timeout in milliseconds");
    timeout.validate = Some(|value| match crate::parse_int(value) {
        Some(ms) if ms > 0 => Ok(()),
        _ => Err("--timeout-ms must be a positive integer.".to_string()),
    });
    root.options.push(timeout);
    root.after_help = AfterHelp::Root;

    let mut login = grouped(
        command(
            "login",
            "Sign in with your browser, for the organizations you choose (-i for an API key)",
        ),
        "Get started:",
    );
    login.options.push(Opt::new(
        "--device",
        "Sign in with a code instead (over SSH, or with no browser)",
    ));
    login.options.push(Opt::new(
        "-i, --interactive",
        "Sign in with an API key instead: paste one, or pass --api-key",
    ));
    with_api_key_options(&mut login);
    login.action = Some(Action::Login);
    let mut login_list = command("list", "List the organizations you can switch to");
    login_list.action = Some(Action::LoginList);
    login.commands.push(login_list);
    root.commands.push(login);

    let mut switch = grouped(
        command(
            "switch",
            "Switch organization; leave out the name to pick from a list",
        ),
        "Account:",
    );
    switch
        .args
        .push(Arg::new("[name-or-id]", "Organization name or id"));
    switch.action = Some(Action::Switch);
    root.commands.push(switch);
    for (name, description, action) in [
        (
            "whoami",
            "Show the account, organization and API in use",
            Action::Whoami,
        ),
        ("logout", "Sign out on this machine", Action::Logout),
    ] {
        let mut cmd = grouped(command(name, description), "Account:");
        cmd.action = Some(action);
        root.commands.push(cmd);
    }

    let mut update = grouped(
        command("update", "Update the CLI to the latest version"),
        "Account:",
    );
    update.options.push(Opt::new(
        "--check",
        "Say whether there's a new version, without installing it",
    ));
    update.action = Some(Action::Update);
    root.commands.push(update);

    let mut init = command("init", "Same as paid login -i");
    init.hidden = true;
    with_api_key_options(&mut init);
    init.action = Some(Action::Init);
    root.commands.push(init);

    let mut profile = grouped(
        command("profile", "Show and switch saved profiles"),
        "Account:",
    );
    profile.action = Some(Action::Profile);
    let mut profile_switch = command("switch", "Switch the active profile");
    profile_switch
        .args
        .push(Arg::new("<name>", "Saved profile name"));
    profile_switch.action = Some(Action::ProfileSwitch);
    profile.commands.push(profile_switch);
    root.commands.push(profile);

    let mut describe = grouped(
        command("describe", "Describe a command's request shape, for agents"),
        "For agents:",
    );
    describe.args.push(Arg::new(
        "<command...>",
        "Command path, e.g. pricing update",
    ));
    describe.action = Some(Action::Describe);
    root.commands.push(describe);

    register_operation_commands(&mut root, manifest);
    add_request_logs_tail(&mut root);
    summarize_resources(&mut root);
    root.help_command = Some((
        "Show help for a command".to_string(),
        Some("Account:".to_string()),
    ));
    root
}

const TAIL_MANAGED_OPTIONS: [&str; 3] = ["--cursor", "--limit", "--created-at[lt]"];

fn add_request_logs_tail(root: &mut PaidCmd) {
    let Some(group) = root
        .find_index("request-logs")
        .map(|index| &mut root.commands[index])
    else {
        return;
    };
    let Some(list) = group.find_index("list").map(|index| &group.commands[index]) else {
        return;
    };
    let mut tail = command(
        "tail",
        "Follow request logs as they arrive, oldest first, until Ctrl-C",
    );
    tail.options = list
        .options
        .iter()
        .filter(|option| !TAIL_MANAGED_OPTIONS.contains(&option.long.as_str()))
        .cloned()
        .collect();
    tail.action = Some(Action::RequestLogsTail);
    group.commands.push(tail);
}

fn register_operation_commands(root: &mut PaidCmd, manifest: &OperationManifest) {
    for (index, op) in manifest.v1.operations.iter().enumerate() {
        add_nested(
            root,
            op,
            Action::Op {
                api: Api::V1,
                index,
                deprecated_alias: None,
            },
            false,
        );
    }

    let mut legacy = command("legacy", "Legacy Paid API commands (api/v2)");
    for (index, op) in manifest.legacy.operations.iter().enumerate() {
        add_nested(
            &mut legacy,
            op,
            Action::Op {
                api: Api::Legacy,
                index,
                deprecated_alias: None,
            },
            false,
        );
        add_operation(
            &mut legacy,
            &op.flat_command_name,
            op,
            Action::Op {
                api: Api::Legacy,
                index,
                deprecated_alias: None,
            },
            true,
        );
    }
    root.commands.push(legacy);

    let taken: Vec<String> = root.commands.iter().map(|c| c.name.clone()).collect();
    let mut alias_groups: Vec<String> = Vec::new();
    for (index, op) in manifest.legacy.operations.iter().enumerate() {
        if let Some(group) = op.command_path.first()
            && (alias_groups.contains(group) || !taken.contains(group))
        {
            if !alias_groups.contains(group) {
                alias_groups.push(group.clone());
            }
            let action = Action::Op {
                api: Api::Legacy,
                index,
                deprecated_alias: Some(op.command_name.clone()),
            };
            add_nested(root, op, action, true);
        }
        if !taken.contains(&op.flat_command_name) {
            let action = Action::Op {
                api: Api::Legacy,
                index,
                deprecated_alias: Some(op.flat_command_name.clone()),
            };
            add_operation(root, &op.flat_command_name.clone(), op, action, true);
        }
    }
}

fn add_nested(root: &mut PaidCmd, op: &CliOperation, action: Action, hidden: bool) {
    let (name, parents) = op.command_path.split_last().expect("a command path");
    let mut parent = root;
    for (depth, group) in parents.iter().enumerate() {
        let index = match parent.find_index(group) {
            Some(index) => index,
            None => {
                let mut created = command(group, &format!("{} operations", title_case(group)));
                created.hidden = hidden && depth == 0;
                parent.commands.push(created);
                parent.commands.len() - 1
            }
        };
        parent = &mut parent.commands[index];
    }
    add_operation(
        parent,
        name,
        op,
        action,
        hidden && op.command_path.len() == 1,
    );
}

pub fn cli_parameters(op: &CliOperation) -> Vec<&crate::ops::CliParameter> {
    op.parameters
        .iter()
        .filter(|p| !op.is_v1() || p.location != "header" || !is_dated_reserved_header(&p.name))
        .collect()
}

pub fn positional_parameter(op: &CliOperation) -> Option<&crate::ops::CliParameter> {
    let path: Vec<_> = cli_parameters(op)
        .into_iter()
        .filter(|p| p.location == "path")
        .collect();
    (path.len() == 1).then(|| path[0])
}

fn add_operation(
    parent: &mut PaidCmd,
    name: &str,
    op: &CliOperation,
    action: Action,
    hidden: bool,
) {
    let index = match parent.find_index(name) {
        Some(index) => index,
        None => {
            let mut created = Cmd::new(name);
            created.hidden = hidden;
            parent.commands.push(created);
            parent.commands.len() - 1
        }
    };
    let cmd = &mut parent.commands[index];

    if let Some(positional) = positional_parameter(op) {
        let words = spaced_lowercase(&positional.name);
        cmd.args.push(Arg::new(
            &format!("[{}]", flag_name(&positional.name)),
            &format!("The {words} (or --{})", flag_name(&positional.name)),
        ));
    }
    cmd.description = op.summary.clone();
    cmd.action = Some(action);

    for parameter in cli_parameters(op) {
        let enum_hint = if parameter.enum_values.is_empty() {
            String::new()
        } else {
            format!(" One of: {}.", js_join(&parameter.enum_values, ", "))
        };
        let required = if parameter.required { " Required." } else { "" };
        if parameter.location == "query" && parameter.schema_type == "object" {
            let mut option = Opt::new(
                &format!("--{} <key=value>", flag_name(&parameter.name)),
                &format!(
                    "Repeatable. Sent as the {}[<key>]=<value> query parameter.{required}",
                    parameter.name
                ),
            )
            .repeatable();
            option.default_list = true;
            cmd.options.push(option);
            continue;
        }
        cmd.options.push(Opt::new(
            &format!("--{} <value>", flag_name(&parameter.name)),
            &format!("{} parameter.{required}{enum_hint}", parameter.location),
        ));
    }
    if let Some(prefix) = &op.dynamic_query_prefix {
        let mut option = Opt::new(
            &format!("--{} <key=value>", dynamic_query_flag_name(prefix)),
            &format!("Repeatable. Sent as the {prefix}<key>=<value> query parameter."),
        )
        .repeatable();
        option.default_list = true;
        cmd.options.push(option);
    }
    if sends_idempotency_key(op) {
        cmd.options.push(Opt::new(
            "--idempotency-key <key>",
            "Idempotency-Key header. Defaults to a new UUID per request; reuse one to retry safely.",
        ));
    }
    if op.has_json_body {
        add_body_options(cmd, op);
    }
}

fn add_body_options(cmd: &mut PaidCmd, op: &CliOperation) {
    let flags = body::field_flags_for(op);
    cmd.args
        .push(Arg::new("[body...]", "key=value pairs (same as -d)"));
    let body_group = if flags.is_empty() {
        None
    } else {
        Some("Body:")
    };
    let mut sorted: Vec<&BodyFlag> = flags.iter().collect();
    sorted.sort_by_key(|flag| !flag.required);
    for flag in sorted {
        let value = match flag.kind {
            Kind::Boolean => "[true|false]",
            Kind::Number => "<number>",
            Kind::Json => "<json>",
            _ => "<value>",
        };
        let option = Opt::new(
            &format!("--{} {value}", flag.flag),
            &body_flag_description(flag),
        )
        .group(body_group);
        cmd.options.push(if flag.kind == Kind::StringList {
            option.repeatable()
        } else {
            option
        });
    }
    let more = Some("More ways to send the body:");
    cmd.options.push(
        Opt::new(
            "-d, --data <key=value>",
            "Set any field; nested as a[b]=value, lists as a[]=value. Repeatable.",
        )
        .repeatable()
        .group(more),
    );
    cmd.options
        .push(Opt::new("--file <path>", "Read the JSON body from a file").group(more));
    cmd.options
        .push(Opt::new("--stdin", "Read the JSON body from stdin").group(more));
    if let Some(Action::Op { api, index, .. }) = &cmd.action {
        cmd.after_help = AfterHelp::Body(
            if *api == Api::V1 {
                "v1".into()
            } else {
                "legacy".into()
            },
            *index,
        );
    }
}

fn body_flag_description(flag: &BodyFlag) -> String {
    let description = flag
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let parts = [
        if flag.required {
            "Required.".to_string()
        } else {
            String::new()
        },
        description,
        if flag.enum_values.is_empty() {
            String::new()
        } else {
            let values: Vec<String> = flag
                .enum_values
                .iter()
                .map(crate::json::js_string)
                .collect();
            format!("One of: {}.", values.join(", "))
        },
        if flag.kind == Kind::StringList {
            "Repeat it for more.".into()
        } else {
            String::new()
        },
        if flag.kind == Kind::Json {
            "JSON, or set its fields with -d.".into()
        } else {
            String::new()
        },
    ];
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn summarize_resources(root: &mut PaidCmd) {
    for cmd in &mut root.commands {
        if cmd.name == "legacy" {
            cmd.help_group = Some("Legacy API:".to_string());
            continue;
        }
        if cmd.commands.is_empty() || cmd.help_group.is_some() {
            continue;
        }
        let names: Vec<String> = cmd.commands.iter().map(|c| c.name.clone()).collect();
        let verbs = verb_summary(&names, 52);
        cmd.description = if cmd.description.ends_with(" operations") {
            verbs
        } else {
            format!("{} · {verbs}", cmd.description)
        };
        cmd.help_group = Some("Resources:".to_string());
    }
}

fn spaced_lowercase(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        out.push(chars[index]);
        if chars[index].is_ascii_lowercase()
            && chars.get(index + 1).is_some_and(char::is_ascii_uppercase)
        {
            out.push(' ');
            out.push(chars[index + 1]);
            index += 2;
            continue;
        }
        index += 1;
    }
    out.to_lowercase()
}

fn title_case(value: &str) -> String {
    value
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn root_footer(theme: &Theme) -> String {
    let example = |command: &str, what: &str| {
        format!(
            "  {} {}{}",
            theme.lime("$"),
            crate::ui::pad_end(command, 43),
            theme.muted(what)
        )
    };
    [
        String::new(),
        theme.heading("Examples:"),
        example("paid login", "Sign in with your browser"),
        example("paid customers list", "Customers, as JSON"),
        example("paid customers list -p", "Customers, as a table"),
        example("paid customers retrieve cus_…", "One customer"),
        example("paid customers create --name \"Acme\"", "A new customer"),
        example("paid customers create --help", "Every field it takes"),
        String::new(),
        theme.muted("Results are JSON. paid whoami shows what's in use."),
    ]
    .join("\n")
}

pub fn body_footer(op: &CliOperation, theme: &Theme) -> String {
    let flags = body::field_flags_for(op);
    let name = op.invocation_name();
    let nested = nested_data_paths(op);
    let mut lines: Vec<String> = Vec::new();
    if !nested.is_empty() {
        lines.push(String::new());
        lines.push(theme.heading("Nested fields (set with -d):"));
        let width = nested
            .iter()
            .map(|(path, _)| crate::ui::js_len(path))
            .max()
            .unwrap_or(0)
            .min(40);
        for (path, ty) in nested.iter().take(24) {
            lines.push(format!(
                "  {}  {}",
                theme.green(&crate::ui::pad_end(path, width)),
                theme.muted(ty)
            ));
        }
        if nested.len() > 24 {
            lines.push(theme.muted(&format!(
                "  … {} more: paid describe {name}",
                nested.len() - 24
            )));
        }
    }
    let notes = format_cli_notes(op);
    if !notes.is_empty() {
        lines.push(String::new());
        lines.push(theme.heading("CLI notes:"));
        lines.extend(notes);
    }
    let mut example = vec![format!("paid {name}")];
    for flag in flags.iter().filter(|f| f.required) {
        example.push(format!(
            "--{} {}",
            flag.flag,
            if flag.kind == Kind::Json {
                "'{…}'"
            } else {
                "…"
            }
        ));
    }
    if let Some((path, _)) = nested.first() {
        example.push(format!("-d {path}=…"));
    }
    lines.push(String::new());
    lines.push(theme.heading("Example:"));
    lines.push(format!("  {} {}", theme.lime("$"), example.join(" ")));
    lines.push(String::new());
    lines.push(theme.muted(&format!("paid describe {name} shows the full schema.")));
    lines.join("\n")
}

pub fn find_operation<'a>(
    manifest: &'a OperationManifest,
    path: &[String],
) -> Option<&'a CliOperation> {
    let parts: Vec<&str> = path
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty() && *p != "paid")
        .collect();
    let legacy_only = parts.first() == Some(&"legacy");
    let search = if legacy_only { &parts[1..] } else { &parts[..] };
    let command_name = search.join(" ");
    let flat = search.join("-");
    let matches = |op: &&CliOperation| {
        op.command_name == command_name
            || op.operation_id == command_name
            || op.operation_id == flat
            || (op.api == "legacy" && op.flat_command_name == flat)
    };
    let v1 = if legacy_only {
        None
    } else {
        manifest.v1.operations.iter().find(matches)
    };
    v1.or_else(|| manifest.legacy.operations.iter().find(matches))
}
