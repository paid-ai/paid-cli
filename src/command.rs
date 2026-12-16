use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OptKind {
    Flag,
    Required,
    Optional,
}

#[derive(Clone, Debug)]
pub struct Opt {
    pub short: Option<String>,
    pub long: String,
    pub flags: String,
    pub description: String,
    pub kind: OptKind,
    pub repeatable: bool,
    pub default_list: bool,
    pub group: Option<String>,
    pub validate: Option<Validator>,
}

pub type Validator = fn(&str) -> Result<(), String>;

impl Opt {
    pub fn new(flags: &str, description: &str) -> Opt {
        let mut short = None;
        let mut long = String::new();
        let mut kind = OptKind::Flag;
        for part in flags.split([' ', ',']).filter(|p| !p.is_empty()) {
            if part.starts_with("--") {
                long = part.to_string();
            } else if part.starts_with('-') {
                short = Some(part.to_string());
            } else if part.starts_with('<') {
                kind = OptKind::Required;
            } else if part.starts_with('[') {
                kind = OptKind::Optional;
            }
        }
        Opt {
            short,
            long,
            flags: flags.to_string(),
            description: description.to_string(),
            kind,
            repeatable: false,
            default_list: false,
            group: None,
            validate: None,
        }
    }

    pub fn repeatable(mut self) -> Opt {
        self.repeatable = true;
        self
    }

    pub fn group(mut self, group: Option<&str>) -> Opt {
        self.group = group.map(str::to_string);
        self
    }

    pub fn key(&self) -> String {
        camelcase(self.long.trim_start_matches('-'))
    }

    fn is(&self, arg: &str) -> bool {
        arg == self.long || self.short.as_deref() == Some(arg)
    }
}

pub fn camelcase(flag: &str) -> String {
    let mut words = flag.split('-');
    let mut out = words.next().unwrap_or("").to_string();
    for word in words {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: String,
    pub required: bool,
    pub variadic: bool,
    pub description: String,
}

impl Arg {
    pub fn new(spec: &str, description: &str) -> Arg {
        let required = spec.starts_with('<');
        let inner = &spec[1..spec.len() - 1];
        let variadic = inner.ends_with("...");
        Arg {
            name: inner.trim_end_matches("...").to_string(),
            required,
            variadic,
            description: description.to_string(),
        }
    }

    pub fn human_name(&self) -> String {
        let name = format!("{}{}", self.name, if self.variadic { "..." } else { "" });
        if self.required {
            format!("<{name}>")
        } else {
            format!("[{name}]")
        }
    }
}

#[derive(Clone, Debug)]
pub enum AfterHelp {
    None,
    Root,
    Body(String, usize),
}

#[derive(Clone, Debug)]
pub struct Cmd<A> {
    pub name: String,
    pub description: String,
    pub hidden: bool,
    pub help_group: Option<String>,
    pub options: Vec<Opt>,
    pub args: Vec<Arg>,
    pub commands: Vec<Cmd<A>>,
    pub action: Option<A>,
    pub help_command: Option<(String, Option<String>)>,
    pub usage: Option<String>,
    pub after_help: AfterHelp,
}

impl<A> Cmd<A> {
    pub fn new(name: &str) -> Cmd<A> {
        Cmd {
            name: name.to_string(),
            description: String::new(),
            hidden: false,
            help_group: None,
            options: Vec::new(),
            args: Vec::new(),
            commands: Vec::new(),
            action: None,
            help_command: None,
            usage: None,
            after_help: AfterHelp::None,
        }
    }

    pub fn find(&self, name: &str) -> Option<&Cmd<A>> {
        self.commands.iter().find(|c| c.name == name)
    }

    pub fn find_index(&self, name: &str) -> Option<usize> {
        self.commands.iter().position(|c| c.name == name)
    }

    pub fn help_command_description(&self) -> Option<&str> {
        if let Some((description, _)) = &self.help_command {
            return Some(description);
        }
        (!self.commands.is_empty() && self.action.is_none() && self.find("help").is_none())
            .then_some("display help for command")
    }

    pub fn help_command_group(&self) -> Option<&str> {
        self.help_command
            .as_ref()
            .and_then(|(_, group)| group.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Str(String),
    List(Vec<String>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn to_js_string(&self) -> String {
        match self {
            Value::Bool(b) => b.to_string(),
            Value::Str(s) => s.clone(),
            Value::List(items) => items.join(","),
        }
    }
}

pub type Values = HashMap<String, Value>;

pub enum Outcome {
    Run {
        path: Vec<usize>,
        values: Vec<Values>,
        args: Vec<Option<ArgValue>>,
    },
    Help {
        path: Vec<usize>,
        error: bool,
    },
    Version,
    Error(String),
    Thrown(String),
}

#[derive(Clone, Debug)]
pub enum ArgValue {
    One(String),
    Many(Vec<String>),
}

struct Parsed {
    operands: Vec<String>,
    unknown: Vec<String>,
}

enum ParseStop {
    Version,
    Error(String),
    Thrown(String),
}

pub fn parse<A>(root: &Cmd<A>, argv: Vec<String>) -> Outcome {
    let mut path: Vec<usize> = Vec::new();
    let mut values: Vec<Values> = Vec::new();
    let mut operands: Vec<String> = Vec::new();
    let mut unknown = argv;

    loop {
        let cmd = at(root, &path);
        let is_root = path.is_empty();
        let mut level = Values::new();
        let parsed = match parse_options(cmd, is_root, unknown, &mut level) {
            Ok(parsed) => parsed,
            Err(ParseStop::Version) => return Outcome::Version,
            Err(ParseStop::Error(message)) => return Outcome::Error(message),
            Err(ParseStop::Thrown(message)) => return Outcome::Thrown(message),
        };
        values.push(level);
        operands.extend(parsed.operands);
        unknown = parsed.unknown;
        let arg_count = operands.len() + unknown.len();

        if let Some(index) = operands.first().and_then(|name| cmd.find_index(name)) {
            path.push(index);
            operands.remove(0);
            continue;
        }
        if cmd.help_command_description().is_some()
            && operands.first().map(String::as_str) == Some("help")
        {
            return match operands.get(1) {
                None => Outcome::Help { path, error: false },
                Some(name) => match cmd.find_index(name) {
                    Some(index) => {
                        path.push(index);
                        Outcome::Help { path, error: false }
                    }
                    None => Outcome::Help { path, error: true },
                },
            };
        }
        if !cmd.commands.is_empty() && arg_count == 0 && cmd.action.is_none() {
            return Outcome::Help { path, error: true };
        }
        if unknown.iter().any(|arg| arg == "-h" || arg == "--help") {
            return Outcome::Help { path, error: false };
        }

        let unknown_option = |unknown: &[String]| -> Option<Outcome> {
            unknown
                .first()
                .map(|flag| Outcome::Error(unknown_option_message(root, &path, flag)))
        };

        if cmd.action.is_some() {
            if let Some(error) = unknown_option(&unknown) {
                return error;
            }
            let all: Vec<String> = operands.into_iter().chain(unknown).collect();
            return match process_arguments(cmd, is_root, all) {
                Ok(args) => Outcome::Run { path, values, args },
                Err(message) => Outcome::Error(message),
            };
        }
        if !operands.is_empty() {
            if !cmd.commands.is_empty() {
                return Outcome::Error(unknown_command_message(cmd, &operands[0]));
            }
            if let Some(error) = unknown_option(&unknown) {
                return error;
            }
            return Outcome::Error(format!("error: {} has nothing to run", cmd.name));
        }
        if let Some(error) = unknown_option(&unknown) {
            return error;
        }
        return Outcome::Help { path, error: true };
    }
}

pub fn at<'a, A>(root: &'a Cmd<A>, path: &[usize]) -> &'a Cmd<A> {
    path.iter().fold(root, |cmd, index| &cmd.commands[*index])
}

fn maybe_option(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-')
}

fn negative_number(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    let (number, exponent) = match rest.split_once('e') {
        Some((number, exponent)) => (number, Some(exponent)),
        None => (rest, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let number_ok = digits(number)
        || number
            .split_once('.')
            .is_some_and(|(int, frac)| int.bytes().all(|b| b.is_ascii_digit()) && digits(frac));
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    number_ok && exponent_ok
}

fn version_option() -> Opt {
    Opt::new("-V, --version", "Show the version")
}

fn parse_options<A>(
    cmd: &Cmd<A>,
    is_root: bool,
    args: Vec<String>,
    values: &mut Values,
) -> Result<Parsed, ParseStop> {
    let mut operands = Vec::new();
    let mut unknown = Vec::new();
    let mut to_unknown = false;
    let version = version_option();
    let find = |arg: &str| -> Option<&Opt> { cmd.options.iter().find(|o| o.is(arg)) };

    let mut index = 0;
    let mut group: Option<String> = None;
    while index < args.len() || group.is_some() {
        let arg = match group.take() {
            Some(arg) => arg,
            None => {
                index += 1;
                args[index - 1].clone()
            }
        };

        if arg == "--" {
            if to_unknown {
                unknown.push(arg);
                unknown.extend(args[index..].iter().cloned());
            } else {
                operands.extend(args[index..].iter().cloned());
            }
            break;
        }

        // `-V, --version` prints the version only before a command name, so a
        // command's own `--version <value>` (a rate card or meter version in
        // its path) reaches that command.
        if is_root && operands.is_empty() && !to_unknown && version.is(&arg) {
            return Err(ParseStop::Version);
        }

        if maybe_option(&arg)
            && let Some(option) = find(&arg)
        {
            match option.kind {
                OptKind::Required => {
                    let Some(value) = args.get(index).cloned() else {
                        return Err(ParseStop::Error(format!(
                            "error: option '{}' argument missing",
                            option.flags
                        )));
                    };
                    index += 1;
                    set(values, option, Some(value))?;
                }
                OptKind::Optional => {
                    let next = args
                        .get(index)
                        .filter(|next| !maybe_option(next) || negative_number(next));
                    let value = next.cloned();
                    if value.is_some() {
                        index += 1;
                    }
                    set(values, option, value)?;
                }
                OptKind::Flag => set(values, option, None)?,
            }
            continue;
        }

        if arg.len() > 2 && arg.starts_with('-') && !arg[1..].starts_with('-') {
            let short: String = arg.chars().take(2).collect();
            if let Some(option) = find(&short) {
                let rest = arg[short.len()..].to_string();
                if option.kind == OptKind::Flag {
                    set(values, option, None)?;
                    group = Some(format!("-{rest}"));
                } else {
                    set(values, option, Some(rest))?;
                }
                continue;
            }
        }

        if arg.starts_with("--")
            && let Some(eq) = arg.find('=')
            && eq > 2
            && let Some(option) = find(&arg[..eq])
            && option.kind != OptKind::Flag
        {
            set(values, option, Some(arg[eq + 1..].to_string()))?;
            continue;
        }

        if !to_unknown && maybe_option(&arg) && !(cmd.commands.is_empty() && negative_number(&arg))
        {
            to_unknown = true;
        }
        if to_unknown {
            unknown.push(arg);
        } else {
            operands.push(arg);
        }
    }
    Ok(Parsed { operands, unknown })
}

fn set(values: &mut Values, option: &Opt, value: Option<String>) -> Result<(), ParseStop> {
    if let (Some(validate), Some(value)) = (option.validate, value.as_deref()) {
        validate(value).map_err(ParseStop::Thrown)?;
    }
    let key = option.key();
    match (option.repeatable, value) {
        (true, Some(value)) => match values.get_mut(&key) {
            Some(Value::List(items)) => items.push(value),
            _ => {
                values.insert(key, Value::List(vec![value]));
            }
        },
        (_, Some(value)) => {
            values.insert(key, Value::Str(value));
        }
        (_, None) => {
            values.insert(key, Value::Bool(true));
        }
    }
    Ok(())
}

fn process_arguments<A>(
    cmd: &Cmd<A>,
    is_root: bool,
    args: Vec<String>,
) -> Result<Vec<Option<ArgValue>>, String> {
    for (index, arg) in cmd.args.iter().enumerate() {
        if arg.required && args.get(index).is_none() {
            return Err(format!("error: missing required argument '{}'", arg.name));
        }
    }
    let variadic_last = cmd.args.last().is_some_and(|arg| arg.variadic);
    if !variadic_last && args.len() > cmd.args.len() {
        let expected = cmd.args.len();
        let s = if expected == 1 { "" } else { "s" };
        let for_subcommand = if is_root {
            String::new()
        } else {
            format!(" for '{}'", cmd.name)
        };
        return Err(format!(
            "error: too many arguments{for_subcommand}. Expected {expected} argument{s} but got {}.",
            args.len()
        ));
    }
    Ok(cmd
        .args
        .iter()
        .enumerate()
        .map(|(index, arg)| {
            if arg.variadic {
                (index < args.len()).then(|| ArgValue::Many(args[index..].to_vec()))
            } else {
                args.get(index).cloned().map(ArgValue::One)
            }
        })
        .collect())
}

fn unknown_option_message<A>(root: &Cmd<A>, path: &[usize], flag: &str) -> String {
    let mut suggestion = String::new();
    if flag.starts_with("--") {
        let mut candidates = Vec::new();
        for depth in (0..=path.len()).rev() {
            let cmd = at(root, &path[..depth]);
            for option in crate::help::visible_options(cmd, depth == 0) {
                candidates.push(option.long.clone());
            }
        }
        suggestion = suggest_similar(flag, &candidates);
    }
    format!("error: unknown option '{flag}'{suggestion}")
}

fn unknown_command_message<A>(cmd: &Cmd<A>, name: &str) -> String {
    let mut candidates: Vec<String> = cmd
        .commands
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| c.name.clone())
        .collect();
    if cmd.help_command_description().is_some() {
        candidates.push("help".to_string());
    }
    format!(
        "error: unknown command '{name}'{}",
        suggest_similar(name, &candidates)
    )
}

fn suggest_similar(word: &str, candidates: &[String]) -> String {
    const MAX_DISTANCE: usize = 3;
    let mut unique: Vec<&String> = Vec::new();
    for candidate in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    let searching_options = word.starts_with("--");
    let word: Vec<u16> = word.trim_start_matches("--").encode_utf16().collect();
    let mut similar: Vec<String> = Vec::new();
    let mut best = MAX_DISTANCE;
    for candidate in unique {
        let candidate = if searching_options {
            &candidate[2.min(candidate.len())..]
        } else {
            candidate.as_str()
        };
        let units: Vec<u16> = candidate.encode_utf16().collect();
        if units.len() <= 1 {
            continue;
        }
        let distance = edit_distance(&word, &units, MAX_DISTANCE);
        let length = word.len().max(units.len()) as f64;
        let similarity = (length - distance as f64) / length;
        if similarity > 0.4 {
            if distance < best {
                best = distance;
                similar = vec![candidate.to_string()];
            } else if distance == best {
                similar.push(candidate.to_string());
            }
        }
    }
    similar.sort_by(|a, b| crate::spec::locale_compare(a, b));
    if searching_options {
        similar = similar.into_iter().map(|c| format!("--{c}")).collect();
    }
    match similar.len() {
        0 => String::new(),
        1 => format!("\n(Did you mean {}?)", similar[0]),
        _ => format!("\n(Did you mean one of {}?)", similar.join(", ")),
    }
}

fn edit_distance(a: &[u16], b: &[u16], max: usize) -> usize {
    if a.len().abs_diff(b.len()) > max {
        return a.len().max(b.len());
    }
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for j in 1..=b.len() {
        for i in 1..=a.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Cmd<u8> {
        let mut root: Cmd<u8> = Cmd::new("paid");
        root.options.push(Opt::new("--env <name>", "env"));
        root.options.push(Opt::new("-p, --pretty", "pretty"));
        let mut group = Cmd::new("customer");
        let mut get = Cmd::new("get");
        get.args.push(Arg::new("[id]", "The id"));
        get.options
            .push(Opt::new("--id <value>", "path parameter."));
        get.options
            .push(Opt::new("-d, --data <key=value>", "data").repeatable());
        get.action = Some(1);
        group.commands.push(get);
        root.commands.push(group);
        root.help_command = Some(("Show help for a command".into(), Some("Account:".into())));
        root
    }

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn takes_global_options_anywhere() {
        let Outcome::Run { path, values, args } = parse(
            &tree(),
            argv("customer get cus_1 --env prod -dfoo=1 -d bar=2 -p"),
        ) else {
            panic!("expected a run");
        };
        assert_eq!(path, [0, 0]);
        assert_eq!(values[0]["env"], Value::Str("prod".into()));
        assert_eq!(values[0]["pretty"], Value::Bool(true));
        assert_eq!(
            values[2]["data"],
            Value::List(vec!["foo=1".into(), "bar=2".into()])
        );
        assert!(matches!(&args[0], Some(ArgValue::One(id)) if id == "cus_1"));
    }

    #[test]
    fn fails_like_commander() {
        let error = |line: &str| match parse(&tree(), argv(line)) {
            Outcome::Error(message) => message,
            _ => panic!("expected an error for {line}"),
        };
        assert_eq!(
            error("customer get a b"),
            "error: too many arguments for 'get'. Expected 1 argument but got 2."
        );
        assert_eq!(
            error("customer get --id"),
            "error: option '--id <value>' argument missing"
        );
        assert_eq!(
            error("customer gett"),
            "error: unknown command 'gett'\n(Did you mean get?)"
        );
        assert_eq!(
            error("customer get --idd x"),
            "error: unknown option '--idd'\n(Did you mean --id?)"
        );
    }

    #[test]
    fn finds_help() {
        assert!(matches!(
            parse(&tree(), argv("")),
            Outcome::Help { error: true, .. }
        ));
        assert!(
            matches!(parse(&tree(), argv("customer get --help")), Outcome::Help { error: false, ref path } if path == &[0, 0])
        );
        assert!(
            matches!(parse(&tree(), argv("help customer")), Outcome::Help { error: false, ref path } if path == &[0])
        );
        assert!(matches!(parse(&tree(), argv("-V")), Outcome::Version));
    }

    #[test]
    fn reads_a_commands_own_version_option_as_a_value() {
        let mut root = tree();
        root.commands[0].commands[0]
            .options
            .push(Opt::new("--version <value>", "path parameter."));
        let Outcome::Run { values, .. } = parse(&root, argv("customer get --version 2")) else {
            panic!("expected a run");
        };
        assert_eq!(values[2]["version"], Value::Str("2".into()));
        assert!(matches!(parse(&root, argv("--version")), Outcome::Version));
    }

    #[test]
    fn negative_numbers() {
        assert!(negative_number("-5"));
        assert!(negative_number("-.5e+3"));
        assert!(!negative_number("-x"));
        assert!(!negative_number("--5"));
    }
}
