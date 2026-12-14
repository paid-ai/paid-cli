use serde_json::Value;

use crate::body::flag_name;
use crate::ops::{CliOperation, CliParameter, CliSchemaField};

pub fn format_operation_describe(operation: &CliOperation) -> String {
    let mut lines = vec![
        format!("Command: paid {}", operation.invocation_name()),
        "Source: generated from OpenAPI".to_string(),
        format!("Operation: {}", operation.operation_id),
        format!("Endpoint: {} {}", operation.method, operation.path),
        format!("Summary: {}", operation.summary),
    ];
    let required: Vec<&CliParameter> = operation.parameters.iter().filter(|p| p.required).collect();
    if !required.is_empty() {
        lines.push(String::new());
        lines.push("Required arguments:".to_string());
        lines.extend(required.into_iter().map(format_parameter_ref));
    }
    if !operation.has_json_body {
        lines.push(String::new());
        lines.push("JSON request body: none".to_string());
        return lines.join("\n");
    }
    lines.push(String::new());
    lines.push(format_operation_schema_help(operation));
    lines.join("\n")
}

fn format_operation_schema_help(operation: &CliOperation) -> String {
    let fields = &operation.request_body_schema_fields;
    let noted: Vec<&CliSchemaField> = fields.iter().filter(|f| has_cli_description(f)).collect();
    let required: Vec<&str> = fields
        .iter()
        .filter(|f| f.requirement == "required" && !f.path.contains('.') && !f.path.ends_with("[]"))
        .map(|f| f.path.as_str())
        .collect();
    let schema_name = if operation.request_body_schema_name.is_empty() {
        "JSON body"
    } else {
        &operation.request_body_schema_name
    };
    let mut lines = vec![
        "JSON request body:".to_string(),
        format!("Schema: {schema_name}"),
        format!(
            "Required top-level fields: {}",
            if required.is_empty() {
                "none".to_string()
            } else {
                required.join(", ")
            }
        ),
    ];
    if !noted.is_empty() {
        lines.push(String::new());
        lines.push("CLI notes:".to_string());
        lines.extend(cli_description_notes(&noted));
    }
    if fields.is_empty() {
        lines.push(String::new());
        lines.push("No JSON request body schema is available.".to_string());
        return lines.join("\n");
    }
    lines.push(String::new());
    lines.push("Fields:".to_string());
    lines.extend(format_schema_tree(fields));
    lines.join("\n")
}

pub fn format_cli_notes(operation: &CliOperation) -> Vec<String> {
    let noted: Vec<&CliSchemaField> = operation
        .request_body_schema_fields
        .iter()
        .filter(|f| has_cli_description(f))
        .collect();
    cli_description_notes(&noted)
}

fn has_cli_description(field: &CliSchemaField) -> bool {
    field
        .cli_description
        .as_deref()
        .is_some_and(|d| !d.is_empty())
}

fn cli_description_notes(fields: &[&CliSchemaField]) -> Vec<String> {
    let mut by_description: Vec<(String, Vec<String>)> = Vec::new();
    for field in fields {
        let Some(description) = field.cli_description.as_ref().filter(|d| !d.is_empty()) else {
            continue;
        };
        let without_lists = field.path.replace("[]", "");
        let name = without_lists.rsplit('.').next().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        match by_description.iter_mut().find(|(d, _)| d == description) {
            Some((_, names)) => {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            None => by_description.push((description.clone(), vec![name])),
        }
    }
    by_description
        .into_iter()
        .map(|(description, names)| format!("- {}: {description}", names.join(", ")))
        .collect()
}

fn format_parameter_ref(parameter: &CliParameter) -> String {
    let mut details = vec![parameter.location.clone(), parameter.schema_type.clone()];
    if !parameter.enum_values.is_empty() {
        details.push(format!("enum: {}", join_values(&parameter.enum_values)));
    }
    let details: Vec<String> = details.into_iter().filter(|d| !d.is_empty()).collect();
    format!("--{}: {}", flag_name(&parameter.name), details.join("; "))
}

fn join_values(values: &[Value]) -> String {
    values
        .iter()
        .map(format_value)
        .collect::<Vec<_>>()
        .join(" | ")
}

fn format_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => crate::json::compact(other),
    }
}

struct Node<'a> {
    segment: String,
    field: Option<&'a CliSchemaField>,
    children: Vec<Node<'a>>,
}

fn format_schema_tree(fields: &[CliSchemaField]) -> Vec<String> {
    let mut root = Node {
        segment: String::new(),
        field: None,
        children: Vec::new(),
    };
    for field in fields {
        let segments: Vec<&str> = field.path.split('.').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            root.field = Some(preferred(root.field, field));
            continue;
        }
        let last = segments.len() - 1;
        let mut current = &mut root;
        for (index, segment) in segments.iter().enumerate() {
            let segment =
                if index == last && !segment.ends_with("[]") && field.ty.starts_with("list<") {
                    format!("{segment}[]")
                } else {
                    segment.to_string()
                };
            let position = match current.children.iter().position(|c| c.segment == segment) {
                Some(position) => position,
                None => {
                    current.children.push(Node {
                        segment,
                        field: None,
                        children: Vec::new(),
                    });
                    current.children.len() - 1
                }
            };
            current = &mut current.children[position];
        }
        current.field = Some(preferred(current.field, field));
    }
    let mut lines = Vec::new();
    for child in &root.children {
        format_node(child, 0, &mut lines);
    }
    lines
}

fn preferred<'a>(
    existing: Option<&'a CliSchemaField>,
    next: &'a CliSchemaField,
) -> &'a CliSchemaField {
    let Some(existing) = existing else {
        return next;
    };
    if next.path.ends_with("[]")
        || (existing.ty.starts_with("list<") && !next.ty.starts_with("list<"))
    {
        next
    } else {
        existing
    }
}

fn format_node(node: &Node, depth: usize, lines: &mut Vec<String>) {
    let (marker, details) = match node.field {
        Some(field) => (
            match field.requirement.as_str() {
                "required" => "*",
                "conditional" => "~",
                _ => "-",
            },
            field_details(field, &node.segment),
        ),
        None => ("-", "object".to_string()),
    };
    lines.push(format!(
        "{}{marker} {}: {details}",
        "  ".repeat(depth),
        node.segment
    ));
    for child in &node.children {
        format_node(child, depth + 1, lines);
    }
}

fn field_details(field: &CliSchemaField, segment: &str) -> String {
    let display_type = if field.ty.starts_with("one of:") {
        "object (variant)".to_string()
    } else if !segment.ends_with("[]") {
        field.ty.clone()
    } else {
        field
            .ty
            .strip_prefix("list<")
            .and_then(|t| t.strip_suffix('>'))
            .filter(|t| !t.is_empty())
            .unwrap_or(&field.ty)
            .to_string()
    };
    let mut details = vec![display_type];
    if !field.enum_values.is_empty() {
        details.push(format!("enum: {}", join_values(&field.enum_values)));
    }
    if let Some(default) = &field.default_value {
        details.push(format!("default: {}", format_value(default)));
    }
    if let Some(example) = &field.example {
        details.push(format!("example: {}", format_value(example)));
    }
    details
        .into_iter()
        .filter(|d| !d.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}
