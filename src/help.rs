use crate::command::{Cmd, Opt, at};
use crate::ui::{Theme, js_len, pad_end, strip_color};

const MIN_WIDTH_TO_WRAP: usize = 40;

pub fn visible_options<A>(cmd: &Cmd<A>, is_root: bool) -> Vec<Opt> {
    let mut options = cmd.options.clone();
    if is_root {
        options.push(Opt::new("-V, --version", "Show the version"));
    }
    options.push(Opt::new("-h, --help", "Show help"));
    options
}

fn usage<A>(cmd: &Cmd<A>) -> String {
    if let Some(usage) = &cmd.usage {
        return usage.clone();
    }
    let mut parts = vec!["[options]".to_string()];
    if !cmd.commands.is_empty() {
        parts.push("[command]".to_string());
    }
    parts.extend(cmd.args.iter().map(|arg| arg.human_name()));
    parts.join(" ")
}

fn default_term<A>(cmd: &Cmd<A>) -> String {
    let mut term = cmd.name.clone();
    if !cmd.options.is_empty() {
        term.push_str(" [options]");
    }
    let args: Vec<String> = cmd.args.iter().map(|arg| arg.human_name()).collect();
    if !args.is_empty() {
        term.push(' ');
        term.push_str(&args.join(" "));
    }
    term
}

struct Item {
    term: String,
    description: String,
}

pub struct HelpContext<'a> {
    pub width: usize,
    pub theme: Theme,
    pub footer: Option<&'a dyn Fn(&Theme) -> String>,
}

pub fn format_help<A>(root: &Cmd<A>, path: &[usize], context: &HelpContext) -> String {
    let cmd = at(root, path);
    let theme = &context.theme;
    let names: Vec<&str> = std::iter::once(root.name.as_str())
        .chain((1..=path.len()).map(|depth| at(root, &path[..depth]).name.as_str()))
        .collect();

    let style_usage_word = |word: &str| -> String {
        if word == "[options]" {
            theme.green(word)
        } else if word == "[command]" {
            theme.bold(word)
        } else if word.starts_with('[') || word.starts_with('<') {
            theme.muted(word)
        } else {
            theme.bold(word)
        }
    };
    let style_term = |term: &str| -> String {
        term.split(' ')
            .map(|word| {
                if word == "[options]" {
                    theme.green(word)
                } else if word.starts_with('[') || word.starts_with('<') {
                    theme.muted(word)
                } else {
                    theme.bold(word)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    let usage_line = format!("{} {}", names.join(" "), usage(cmd));
    let styled_usage = usage_line
        .split(' ')
        .map(style_usage_word)
        .collect::<Vec<_>>()
        .join(" ");

    let arguments: Vec<Item> = if cmd.args.iter().any(|arg| !arg.description.is_empty()) {
        cmd.args
            .iter()
            .map(|arg| Item {
                term: theme.muted(&arg.name),
                description: arg.description.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };

    let options = visible_options(cmd, path.is_empty());
    let mut option_groups: Vec<(String, Vec<Item>)> = Vec::new();
    for option in &cmd.options {
        let group = option
            .group
            .clone()
            .unwrap_or_else(|| "Options:".to_string());
        if !option_groups.iter().any(|(g, _)| *g == group) {
            option_groups.push((group, Vec::new()));
        }
    }
    for option in &options {
        let group = option
            .group
            .clone()
            .unwrap_or_else(|| "Options:".to_string());
        let item = Item {
            term: theme.green(&option.flags),
            description: option_description(option),
        };
        match option_groups.iter_mut().find(|(g, _)| *g == group) {
            Some((_, items)) => items.push(item),
            None => option_groups.push((group, vec![item])),
        }
    }

    let parent_is_root = path.is_empty();
    let parent_uses_default_terms =
        parent_is_root || cmd.name == "profile" || (cmd.name == "legacy" && path.len() == 1);
    let relative: Vec<&str> = names[1..].to_vec();
    let mut command_groups: Vec<(String, Vec<Item>)> = Vec::new();
    let group_of = |sub: &Cmd<A>| {
        sub.help_group
            .clone()
            .unwrap_or_else(|| "Commands:".to_string())
    };
    for sub in &cmd.commands {
        let group = group_of(sub);
        if !command_groups.iter().any(|(g, _)| *g == group) {
            command_groups.push((group, Vec::new()));
        }
    }
    let mut add_command =
        |group: String, item: Item| match command_groups.iter_mut().find(|(g, _)| *g == group) {
            Some((_, items)) => items.push(item),
            None => command_groups.push((group, vec![item])),
        };
    for sub in cmd.commands.iter().filter(|sub| !sub.hidden) {
        let term = if parent_uses_default_terms {
            default_term(sub)
        } else {
            let mut words = relative.clone();
            words.push(&sub.name);
            format!("{} {}", words.join(" "), usage(sub))
        };
        add_command(
            group_of(sub),
            Item {
                term: style_term(&term),
                description: sub.description.clone(),
            },
        );
    }
    if let Some(description) = cmd.help_command_description() {
        let group = cmd.help_command_group().unwrap_or("Commands:").to_string();
        add_command(
            group,
            Item {
                term: style_term("help [command]"),
                description: description.to_string(),
            },
        );
    }

    let term_width = arguments
        .iter()
        .chain(option_groups.iter().flat_map(|(_, items)| items))
        .chain(command_groups.iter().flat_map(|(_, items)| items))
        .map(|item| display_width(&item.term))
        .max()
        .unwrap_or(0);

    let mut output = vec![
        format!("{} {styled_usage}", theme.heading("Usage:")),
        String::new(),
    ];
    if !cmd.description.is_empty() {
        output.push(box_wrap(&cmd.description, context.width));
        output.push(String::new());
    }
    let mut push_list = |heading: &str, items: &[Item]| {
        if items.is_empty() {
            return;
        }
        output.push(theme.heading(heading));
        for item in items {
            output.push(format_item(
                &item.term,
                term_width,
                &item.description,
                context.width,
            ));
        }
        output.push(String::new());
    };
    push_list("Arguments:", &arguments);
    for (group, items) in &option_groups {
        push_list(group, items);
    }
    for (group, items) in &command_groups {
        push_list(group, items);
    }

    let mut text = output.join("\n");
    if let Some(footer) = context.footer {
        text.push_str(&footer(theme));
        text.push('\n');
    }
    text
}

fn option_description(option: &Opt) -> String {
    if option.default_list && option.kind != crate::command::OptKind::Flag {
        if option.description.is_empty() {
            return "(default: [])".to_string();
        }
        return format!("{} (default: [])", option.description);
    }
    option.description.clone()
}

fn display_width(text: &str) -> usize {
    js_len(&strip_color(text))
}

fn format_item(term: &str, term_width: usize, description: &str, help_width: usize) -> String {
    const INDENT: &str = "  ";
    if description.is_empty() {
        return format!("{INDENT}{term}");
    }
    let padded = pad_end(term, term_width + js_len(term) - display_width(term));
    let remaining = help_width as isize - term_width as isize - 4;
    let formatted = if remaining < MIN_WIDTH_TO_WRAP as isize || preformatted(description) {
        description.to_string()
    } else {
        box_wrap(description, remaining as usize)
            .replace('\n', &format!("\n{}", " ".repeat(term_width + 2)))
    };
    format!(
        "{INDENT}{padded}  {}",
        formatted.replace('\n', &format!("\n{INDENT}"))
    )
}

fn preformatted(text: &str) -> bool {
    text.split('\n').skip(1).any(|line| {
        line.chars()
            .next()
            .is_some_and(|c| c.is_whitespace() && c != '\r')
    })
}

fn box_wrap(text: &str, width: usize) -> String {
    if width < MIN_WIDTH_TO_WRAP {
        return text.to_string();
    }
    let mut wrapped = Vec::new();
    for line in text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let chunks = chunks(line);
        let Some((first, rest)) = chunks.split_first() else {
            wrapped.push(String::new());
            continue;
        };
        let mut current = first.clone();
        let mut current_width = display_width(first);
        for chunk in rest {
            let chunk_width = display_width(chunk);
            if current_width + chunk_width <= width {
                current.push_str(chunk);
                current_width += chunk_width;
                continue;
            }
            wrapped.push(current);
            current = chunk.trim_start().to_string();
            current_width = display_width(&current);
        }
        wrapped.push(current);
    }
    wrapped.join("\n")
}

fn chunks(line: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    for c in line.chars() {
        if c.is_whitespace() {
            if in_word {
                chunks.push(std::mem::take(&mut current));
                in_word = false;
            }
            current.push(c);
        } else {
            in_word = true;
            current.push(c);
        }
    }
    if in_word {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_like_commander() {
        assert_eq!(
            box_wrap(
                "Paid API host, e.g. https://api.paid.ai (the CLI adds /v1)",
                53
            ),
            "Paid API host, e.g. https://api.paid.ai (the CLI adds\n/v1)"
        );
    }
}
