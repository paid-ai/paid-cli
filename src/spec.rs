use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::ops::{CliOperation, CliParameter, CliSchemaField, LoadedDatedOpenApi, LoadedOpenApi};

const HTTP_METHODS: [&str; 8] = [
    "delete", "get", "head", "options", "patch", "post", "put", "trace",
];
pub const FALLBACK_LEGACY_BASE_URL: &str = "https://api.agentpaid.io/api/v2";
const DATED_FALLBACK_SERVER: &str = "https://api.paid.ai/v1";
const OPERATION_VERBS: [&str; 38] = [
    "activate",
    "archive",
    "backfill",
    "batch",
    "cancel",
    "commit",
    "create",
    "deactivate",
    "delete",
    "end",
    "finalize",
    "get",
    "grant",
    "ingest",
    "list",
    "mark",
    "pause",
    "pay",
    "preview",
    "publish",
    "refresh",
    "regenerate",
    "resend",
    "restore",
    "resume",
    "retrieve",
    "roll",
    "rotate",
    "seal",
    "search",
    "send",
    "sync",
    "test",
    "unarchive",
    "unpublish",
    "update",
    "upsert",
    "void",
];

type Record = Map<String, Value>;

pub fn read_document(spec_path: &Path) -> Result<Record, String> {
    let text = std::fs::read_to_string(spec_path)
        .map_err(|error| format!("Couldn't read {}: {error}", spec_path.display()))?;
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)
        .map_err(|error| format!("Couldn't parse {}: {error}", spec_path.display()))?;
    Ok(match yaml_to_json(yaml) {
        Value::Object(map) => map,
        _ => Map::new(),
    })
}

fn yaml_to_json(value: serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Y;
    match value {
        Y::Null => Value::Null,
        Y::Bool(b) => Value::Bool(b),
        Y::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::from(i)
            } else if let Some(u) = n.as_u64() {
                Value::from(u)
            } else {
                n.as_f64()
                    .and_then(serde_json::Number::from_f64)
                    .map_or(Value::Null, Value::Number)
            }
        }
        Y::String(s) => Value::String(s),
        Y::Sequence(items) => Value::Array(items.into_iter().map(yaml_to_json).collect()),
        Y::Mapping(mapping) => {
            let mut map = Map::new();
            for (key, value) in mapping {
                let key = match key {
                    Y::String(s) => s,
                    Y::Null => String::new(),
                    other => match yaml_to_json(other) {
                        Value::String(s) => s,
                        json => json.to_string(),
                    },
                };
                map.insert(key, yaml_to_json(value));
            }
            Value::Object(map)
        }
        Y::Tagged(tagged) => yaml_to_json(tagged.value),
    }
}

#[allow(dead_code)]
pub fn find_repo_spec(start: &Path, relative: &str) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(current) = dir {
        let candidate = current.join("apps/backend/fern/openapi").join(relative);
        if candidate.exists() {
            return Some(candidate);
        }
        dir = current.parent();
    }
    None
}

pub fn assert_unique_commands(operations: &[CliOperation]) -> Result<(), String> {
    let mut seen: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for operation in operations {
        if let Some(other) = seen.get(operation.command_name.as_str()) {
            return Err(format!(
                "{other} and {} both become \"paid {}\". Give one an x-paid-cli-command.",
                operation.operation_id,
                operation.invocation_name()
            ));
        }
        seen.insert(&operation.command_name, &operation.operation_id);
    }
    Ok(())
}

pub fn load_legacy(spec_path: Option<&Path>) -> Result<LoadedOpenApi, String> {
    let spec_path = spec_path.ok_or_else(|| {
        "Unable to find the Paid OpenAPI spec. Set PAID_OPENAPI_SPEC to the spec path.".to_string()
    })?;
    let document = read_document(spec_path)?;
    let operations = operations_from_document(&document, "legacy")?;
    assert_unique_commands(&operations)?;
    let default_base_url =
        first_server_url(&document).unwrap_or_else(|| FALLBACK_LEGACY_BASE_URL.to_string());
    Ok(LoadedOpenApi {
        default_base_url,
        operations,
    })
}

pub fn load_dated(spec_path: Option<&Path>) -> Result<LoadedDatedOpenApi, String> {
    let document = match spec_path {
        Some(path) => read_document(path)?,
        None => Map::new(),
    };
    let loaded = dated_from_document(&document)?;
    assert_unique_commands(&loaded.operations)?;
    Ok(loaded)
}

pub fn dated_from_document(document: &Record) -> Result<LoadedDatedOpenApi, String> {
    let server = first_server_url(document).unwrap_or_else(|| DATED_FALLBACK_SERVER.to_string());
    let (origin, pathname) = split_url(&server)?;
    Ok(LoadedDatedOpenApi {
        default_base_url: origin,
        path_prefix: pathname.trim_end_matches('/').to_string(),
        version: as_record(document.get("info"))
            .and_then(|info| string_value(info.get("version")))
            .unwrap_or_default(),
        operations: operations_from_document(document, "v1")?,
    })
}

fn first_server_url(document: &Record) -> Option<String> {
    as_array(document.get("servers"))
        .first()
        .and_then(|server| as_record(Some(server)))
        .and_then(|server| string_value(server.get("url")))
}

fn split_url(url: &str) -> Result<(String, String), String> {
    let invalid = || format!("Invalid URL: {url}");
    let (scheme, rest) = url.split_once("://").ok_or_else(invalid)?;
    let scheme = scheme.to_ascii_lowercase();
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host_port.is_empty() {
        return Err(invalid());
    }
    let mut host_port = host_port.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => Some(":80"),
        "https" => Some(":443"),
        _ => None,
    };
    if let Some(port) = default_port
        && let Some(stripped) = host_port.strip_suffix(port)
    {
        host_port = stripped.to_string();
    }
    let after = &rest[authority_end..];
    let path_end = after.find(['?', '#']).unwrap_or(after.len());
    let pathname = if after[..path_end].is_empty() {
        "/".to_string()
    } else {
        after[..path_end].to_string()
    };
    Ok((format!("{scheme}://{host_port}"), pathname))
}

pub fn operations_from_document(document: &Record, api: &str) -> Result<Vec<CliOperation>, String> {
    let empty = Map::new();
    let paths = as_record(document.get("paths")).unwrap_or(&empty);
    let mut operations = Vec::new();

    for (openapi_path, raw_path_item) in paths {
        let Some(path_item) = as_record(Some(raw_path_item)) else {
            continue;
        };
        let path_parameters = parameter_list(path_item.get("parameters"));

        for (method, raw_operation) in path_item {
            if !HTTP_METHODS.contains(&method.as_str()) {
                continue;
            }
            let operation = as_record(Some(raw_operation));
            let operation_id = operation.and_then(|op| string_value(op.get("operationId")));
            let (Some(operation), Some(operation_id)) = (operation, operation_id) else {
                return Err(format!(
                    "{} {openapi_path} is missing operationId",
                    method.to_uppercase()
                ));
            };

            let request_body = as_record(operation.get("requestBody"));
            let content = request_body.and_then(|body| as_record(body.get("content")));
            let (schema_name, schema_fields) = request_body_schema(document, request_body);
            let parameters = path_parameters
                .iter()
                .copied()
                .chain(parameter_list(operation.get("parameters")))
                .map(parameter_from_document)
                .collect();
            let tags = string_array(operation.get("tags"));
            let command_path = command_path_from_operation(
                operation,
                &operation_id,
                method,
                openapi_path,
                &tags,
                api,
            )?;

            operations.push(CliOperation {
                api: api.to_string(),
                command_name: command_path.join(" "),
                command_path,
                flat_command_name: kebab_case(&operation_id),
                method: method.to_uppercase(),
                path: openapi_path.clone(),
                summary: string_value(operation.get("summary"))
                    .or_else(|| string_value(operation.get("description")))
                    .unwrap_or_else(|| operation_id.clone()),
                description: string_value(operation.get("description")).unwrap_or_default(),
                operation_id,
                tags,
                parameters,
                has_json_body: content.is_some_and(|c| truthy(c.get("application/json"))),
                request_body_required: request_body.is_some_and(|b| truthy(b.get("required"))),
                request_body_schema_name: schema_name,
                request_body_schema_fields: schema_fields,
                dynamic_query_prefix: string_value(operation.get("x-paid-dynamic-query-prefix")),
                beta: if api == "v1" {
                    string_value(operation.get("x-paid-beta"))
                } else {
                    None
                },
                graduated_beta: if api == "v1" {
                    string_value(operation.get("x-paid-graduated-beta"))
                } else {
                    None
                },
            });
        }
    }

    operations.sort_by(|left, right| locale_compare(&left.command_name, &right.command_name));
    Ok(operations)
}

fn command_path_from_operation(
    operation: &Record,
    operation_id: &str,
    method: &str,
    openapi_path: &str,
    tags: &[String],
    api: &str,
) -> Result<Vec<String>, String> {
    let explicit = string_value(operation.get("x-cli-command"))
        .or_else(|| string_value(operation.get("x-paid-cli-command")));
    if let Some(explicit) = explicit {
        return Ok(explicit
            .split_whitespace()
            .map(kebab_case)
            .filter(|part| !part.is_empty())
            .collect());
    }

    let group = command_group_name(tags, openapi_path, api);
    let action = command_action_name(operation_id, &group, method, openapi_path, api)?;

    if api == "v1" && action == "get" && !openapi_path.contains('{') {
        return Ok(vec![group]);
    }
    Ok(vec![group, action])
}

fn command_group_name(tags: &[String], openapi_path: &str, api: &str) -> String {
    let source = tags
        .first()
        .cloned()
        .or_else(|| static_path_segments(openapi_path).into_iter().next())
        .unwrap_or_else(|| "api".to_string());
    let tag = kebab_case(&source);
    if api == "v1" {
        tag
    } else {
        singular_resource_name(&tag)
    }
}

fn command_action_name(
    operation_id: &str,
    group: &str,
    method: &str,
    openapi_path: &str,
    api: &str,
) -> Result<String, String> {
    let tokens = split_words(operation_id);
    let verb = tokens.first().cloned();
    let Some(verb) = verb.filter(|verb| OPERATION_VERBS.contains(&verb.as_str())) else {
        return Err(format!(
            "{} {openapi_path} has operationId \"{operation_id}\" with unrecognized CLI operation verb \"{}\". Expected one of: {}.",
            method.to_uppercase(),
            tokens.first().map(String::as_str).unwrap_or(""),
            OPERATION_VERBS.join(", ")
        ));
    };

    let resource = if api == "v1" {
        singular_resource_name(group)
    } else {
        group.to_string()
    };
    let mut action = strip_leading_resource_tokens(&tokens[1..], &resource);
    let (external, without_external) = strip_trailing_tokens(&action, &["by", "external", "id"]);
    action = strip_trailing_tokens(&without_external, &["by", "id"]).1;

    if action.is_empty() {
        let own_segment = group.rsplit('-').next().unwrap_or("").to_string();
        let tail: Vec<String> = static_path_tail(openapi_path)
            .into_iter()
            .filter(|token| token != "external")
            .filter(|token| {
                api != "v1" || (*token != own_segment && *token != singular_segment(&own_segment))
            })
            .collect();
        action = if !tail.is_empty() && tail.join("-") != verb {
            std::iter::once(verb.clone()).chain(tail).collect()
        } else {
            vec![verb.clone()]
        };
    } else if verb != "get" && verb != "list" {
        action.insert(0, verb.clone());
    }

    if external && verb != "upsert" {
        action.push("external".to_string());
    }
    Ok(action.join("-"))
}

fn strip_leading_resource_tokens(tokens: &[String], group: &str) -> Vec<String> {
    let singular: Vec<String> = group.split('-').map(str::to_string).collect();
    let mut plural = singular[..singular.len() - 1].to_vec();
    plural.push(plural_segment(
        singular.last().map(String::as_str).unwrap_or(""),
    ));

    for candidate in [plural, singular] {
        if candidate.iter().any(String::is_empty) {
            continue;
        }
        if candidate
            .iter()
            .enumerate()
            .all(|(index, token)| tokens.get(index) == Some(token))
        {
            return tokens[candidate.len()..].to_vec();
        }
    }
    tokens.to_vec()
}

fn strip_trailing_tokens(tokens: &[String], suffix: &[&str]) -> (bool, Vec<String>) {
    if tokens.len() < suffix.len() {
        return (false, tokens.to_vec());
    }
    let start = tokens.len() - suffix.len();
    let matched = suffix
        .iter()
        .enumerate()
        .all(|(index, token)| tokens[start + index] == *token);
    if matched {
        (true, tokens[..start].to_vec())
    } else {
        (false, tokens.to_vec())
    }
}

fn static_path_tail(openapi_path: &str) -> Vec<String> {
    static_path_segments(openapi_path)
        .into_iter()
        .skip(1)
        .flat_map(|segment| segment.split('-').map(str::to_string).collect::<Vec<_>>())
        .collect()
}

fn static_path_segments(openapi_path: &str) -> Vec<String> {
    openapi_path
        .split('/')
        .filter(|segment| !segment.is_empty() && !segment.starts_with('{'))
        .map(kebab_case)
        .collect()
}

fn split_words(value: &str) -> Vec<String> {
    kebab_case(value)
        .split('-')
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

fn singular_resource_name(value: &str) -> String {
    value
        .split('-')
        .map(singular_segment)
        .collect::<Vec<_>>()
        .join("-")
}

fn singular_segment(value: &str) -> String {
    if value.ends_with("ies") && value.len() > 3 {
        format!("{}y", &value[..value.len() - 3])
    } else if value == "aliases" {
        "alias".to_string()
    } else if value.ends_with('s') && value.len() > 1 {
        value[..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn plural_segment(value: &str) -> String {
    if value.ends_with('y') && value.len() > 1 {
        format!("{}ies", &value[..value.len() - 1])
    } else if value.ends_with('s') {
        format!("{value}es")
    } else {
        format!("{value}s")
    }
}

fn parameter_from_document(parameter: &Record) -> CliParameter {
    let schema = as_record(parameter.get("schema"));
    let location = parameter
        .get("in")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "path" | "query" | "header" | "cookie"))
        .unwrap_or("query");
    CliParameter {
        name: string_value(parameter.get("name")).unwrap_or_default(),
        location: location.to_string(),
        required: truthy(parameter.get("required")),
        description: string_value(parameter.get("description")).unwrap_or_default(),
        schema_type: schema_type(schema),
        enum_values: as_array(schema.and_then(|s| s.get("enum"))).to_vec(),
    }
}

fn request_body_schema(
    document: &Record,
    request_body: Option<&Record>,
) -> (String, Vec<CliSchemaField>) {
    let schema = request_body
        .and_then(|body| as_record(body.get("content")))
        .and_then(|content| as_record(content.get("application/json")))
        .and_then(|json| as_record(json.get("schema")));
    let Some(schema) = schema else {
        return (String::new(), Vec::new());
    };
    let name = schema_display_name(schema).unwrap_or_else(|| "JSON body".to_string());
    let fields = schema_fields(document, schema, "", "required", &HashSet::new(), false);
    (name, merge_schema_fields(fields))
}

fn schema_fields(
    document: &Record,
    schema: &Record,
    field_path: &str,
    requirement: &'static str,
    seen_refs: &HashSet<String>,
    force_conditional: bool,
) -> Vec<CliSchemaField> {
    if let Some(reference) = string_value(schema.get("$ref")) {
        let resolved = if seen_refs.contains(&reference) {
            None
        } else {
            resolve_schema_ref(document, &reference)
        };
        let Some(resolved) = resolved else {
            let last = reference.rsplit('/').next().unwrap_or("").to_string();
            return if field_path.is_empty() {
                Vec::new()
            } else {
                vec![schema_field(field_path, schema, requirement, Some(last))]
            };
        };
        let mut seen = seen_refs.clone();
        seen.insert(reference);
        return schema_fields(
            document,
            resolved,
            field_path,
            requirement,
            &seen,
            force_conditional,
        );
    }

    let variants: Vec<&Record> = as_array(schema.get("oneOf"))
        .iter()
        .chain(as_array(schema.get("anyOf")))
        .filter_map(|item| as_record(Some(item)))
        .collect();
    if !variants.is_empty() {
        let names: Vec<String> = variants
            .iter()
            .filter_map(|variant| schema_display_name(variant))
            .filter(|name| !name.is_empty())
            .collect();
        let label = if names.is_empty() {
            "variants".to_string()
        } else {
            names.join(", ")
        };
        let mut fields = Vec::new();
        if !field_path.is_empty() {
            fields.push(schema_field(
                field_path,
                schema,
                requirement,
                Some(format!("one of: {label}")),
            ));
        }
        for variant in variants {
            fields.extend(schema_fields(
                document,
                variant,
                field_path,
                requirement,
                seen_refs,
                true,
            ));
        }
        return fields;
    }

    let all_of: Vec<&Record> = as_array(schema.get("allOf"))
        .iter()
        .filter_map(|item| as_record(Some(item)))
        .collect();
    if !all_of.is_empty() {
        let mut fields = Vec::new();
        if !field_path.is_empty() {
            fields.push(schema_field(field_path, schema, requirement, None));
        }
        for member in all_of {
            fields.extend(schema_fields(
                document,
                member,
                field_path,
                requirement,
                seen_refs,
                force_conditional,
            ));
        }
        return fields;
    }

    let own_requirement = force_conditional_requirement(requirement, force_conditional);
    let mut fields = Vec::new();
    if !field_path.is_empty() {
        fields.push(schema_field(field_path, schema, own_requirement, None));
    }
    let ty = schema_type(Some(schema));
    if ty == "array" {
        if let Some(items) = as_record(schema.get("items")) {
            fields.extend(schema_fields(
                document,
                items,
                &format!("{field_path}[]"),
                own_requirement,
                seen_refs,
                force_conditional,
            ));
        }
        return fields;
    }

    let Some(properties) = as_record(schema.get("properties")) else {
        return fields;
    };
    if ty != "object" {
        return fields;
    }
    let required: HashSet<String> = string_array(schema.get("required")).into_iter().collect();
    for (name, raw_property) in properties {
        let Some(property) = as_record(Some(raw_property)) else {
            continue;
        };
        let child_path = if field_path.is_empty() {
            name.clone()
        } else {
            format!("{field_path}.{name}")
        };
        fields.extend(schema_fields(
            document,
            property,
            &child_path,
            child_requirement(requirement, required.contains(name), force_conditional),
            seen_refs,
            force_conditional,
        ));
    }
    fields
}

fn schema_field(
    field_path: &str,
    schema: &Record,
    requirement: &'static str,
    type_override: Option<String>,
) -> CliSchemaField {
    CliSchemaField {
        path: field_path.to_string(),
        ty: type_override.unwrap_or_else(|| schema_type_label(schema)),
        requirement: requirement.to_string(),
        description: string_value(schema.get("description")).unwrap_or_default(),
        enum_values: as_array(schema.get("enum")).to_vec(),
        nullable: allows_null(schema),
        cli_description: string_value(schema.get("x-paid-cli-describe")),
        default_value: schema.get("default").cloned(),
        example: schema.get("example").cloned(),
    }
}

fn merge_schema_fields(fields: Vec<CliSchemaField>) -> Vec<CliSchemaField> {
    let mut groups: Vec<(String, Vec<CliSchemaField>)> = Vec::new();
    for field in fields {
        match groups.iter_mut().find(|(path, _)| *path == field.path) {
            Some((_, group)) => group.push(field),
            None => groups.push((field.path.clone(), vec![field])),
        }
    }

    let mut merged: Vec<CliSchemaField> = groups
        .into_iter()
        .filter(|(path, _)| !path.is_empty())
        .map(|(path, group)| {
            let ty = unique(group.iter().map(|field| field.ty.clone())).join(" | ");
            let description = unique(
                group
                    .iter()
                    .map(|field| field.description.clone())
                    .filter(|description| !description.is_empty()),
            )
            .join(" ");
            let enum_values = unique(group.iter().flat_map(|field| field.enum_values.clone()));
            CliSchemaField {
                path,
                ty,
                requirement: merge_requirements(
                    group.iter().map(|field| field.requirement.as_str()),
                )
                .to_string(),
                description,
                enum_values,
                nullable: group.iter().any(|field| field.nullable),
                cli_description: group.iter().find_map(|field| field.cli_description.clone()),
                default_value: group.iter().find_map(|field| field.default_value.clone()),
                example: group.iter().find_map(|field| field.example.clone()),
            }
        })
        .collect();
    merged.sort_by(|left, right| locale_compare(&left.path, &right.path));
    merged
}

fn unique<T: PartialEq>(values: impl Iterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn schema_display_name(schema: &Record) -> Option<String> {
    if let Some(title) = string_value(schema.get("title")) {
        return Some(title);
    }
    if let Some(reference) = string_value(schema.get("$ref")) {
        return Some(reference.rsplit('/').next().unwrap_or("").to_string());
    }
    as_array(schema.get("oneOf"))
        .iter()
        .chain(as_array(schema.get("anyOf")))
        .filter_map(|item| as_record(Some(item)))
        .filter_map(schema_display_name)
        .find(|name| !name.is_empty())
}

fn resolve_schema_ref<'a>(document: &'a Record, reference: &str) -> Option<&'a Record> {
    let name = reference.strip_prefix("#/components/schemas/")?;
    let schemas =
        as_record(document.get("components")).and_then(|c| as_record(c.get("schemas")))?;
    as_record(schemas.get(name))
}

fn schema_type_label(schema: &Record) -> String {
    let ty = schema_type(Some(schema));
    if ty == "array" {
        return match as_record(schema.get("items")) {
            Some(items) => format!("list<{}>", schema_type_label(items)),
            None => "list".to_string(),
        };
    }
    match string_value(schema.get("format")) {
        Some(format) => format!("{ty} ({format})"),
        None => ty,
    }
}

fn child_requirement(
    parent: &'static str,
    required: bool,
    force_conditional: bool,
) -> &'static str {
    if !required {
        "optional"
    } else if force_conditional || parent != "required" {
        "conditional"
    } else {
        "required"
    }
}

fn force_conditional_requirement(
    requirement: &'static str,
    force_conditional: bool,
) -> &'static str {
    if force_conditional && requirement == "required" {
        "conditional"
    } else {
        requirement
    }
}

fn merge_requirements<'a>(requirements: impl Iterator<Item = &'a str>) -> &'static str {
    let all: Vec<&str> = requirements.collect();
    let has = |value: &str| all.contains(&value);
    if has("conditional") || (has("required") && has("optional")) {
        "conditional"
    } else if has("required") {
        "required"
    } else {
        "optional"
    }
}

fn parameter_list(value: Option<&Value>) -> Vec<&Record> {
    as_array(value)
        .iter()
        .filter_map(|item| as_record(Some(item)))
        .collect()
}

fn allows_null(schema: &Record) -> bool {
    let typed_null = match schema.get("type") {
        Some(Value::Array(types)) => types.iter().any(|ty| ty == "null"),
        Some(Value::String(ty)) => ty == "null",
        _ => false,
    };
    typed_null
        || truthy(schema.get("nullable"))
        || as_array(schema.get("oneOf"))
            .iter()
            .chain(as_array(schema.get("anyOf")))
            .filter_map(|member| as_record(Some(member)))
            .any(allows_null)
}

fn schema_type(schema: Option<&Record>) -> String {
    let Some(schema) = schema else {
        return "string".to_string();
    };
    if truthy(schema.get("$ref")) {
        return "object".to_string();
    }
    match schema.get("type") {
        Some(Value::Array(types)) => types
            .iter()
            .filter_map(Value::as_str)
            .find(|ty| *ty != "null")
            .unwrap_or("string")
            .to_string(),
        Some(Value::String(ty)) => ty.clone(),
        _ => "string".to_string(),
    }
}

pub fn kebab_case(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut split = String::with_capacity(value.len() + 4);
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if (current.is_ascii_lowercase() || current.is_ascii_digit())
            && chars.get(index + 1).is_some_and(char::is_ascii_uppercase)
        {
            split.push(current);
            split.push('-');
            split.push(chars[index + 1]);
            index += 2;
        } else {
            split.push(current);
            index += 1;
        }
    }
    let mut out = String::with_capacity(split.len());
    let mut in_run = false;
    for c in split.chars() {
        if c == '_' || c.is_whitespace() {
            if !in_run {
                out.push('-');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out.to_lowercase()
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    as_array(value)
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn string_value(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn as_array(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn as_record(value: Option<&Value>) -> Option<&Record> {
    match value {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

pub fn locale_compare(left: &str, right: &str) -> Ordering {
    let primary = |s: &str| s.chars().map(primary_weight).collect::<Vec<_>>();
    let tertiary = |s: &str| {
        s.chars()
            .map(|c| u8::from(c.is_uppercase()))
            .collect::<Vec<_>>()
    };
    primary(left)
        .cmp(&primary(right))
        .then_with(|| tertiary(left).cmp(&tertiary(right)))
}

fn primary_weight(c: char) -> u32 {
    const PUNCTUATION: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    if c.is_whitespace() {
        return 0;
    }
    if let Some(index) = PUNCTUATION.find(c) {
        return index as u32;
    }
    if c.is_ascii_digit() {
        return 100 + (c as u32 - '0' as u32);
    }
    if c.is_ascii_alphabetic() {
        return 200 + (c.to_ascii_lowercase() as u32 - 'a' as u32);
    }
    1000 + c as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kebab_case_matches_the_ts_regexes() {
        assert_eq!(
            kebab_case("listCustomersByExternalId"),
            "list-customers-by-external-id"
        );
        assert_eq!(kebab_case("a1B2C"), "a1-b2-c");
        assert_eq!(kebab_case("ABc"), "abc");
        assert_eq!(kebab_case("foo__bar baz"), "foo-bar-baz");
    }

    #[test]
    fn locale_compare_orders_like_javascript() {
        let mut names = vec![
            "abc", "ab.c", "AB", "Ab", "aB", "ab", "a-b", "a_b", "a b", "a",
        ];
        names.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(
            names,
            [
                "a", "a b", "a_b", "a-b", "ab", "aB", "Ab", "AB", "ab.c", "abc"
            ]
        );
    }

    #[test]
    fn refuses_an_unknown_verb() {
        let document: Record =
            serde_json::from_str(r#"{"paths":{"/widgets":{"post":{"operationId":"frobWidget"}}}}"#)
                .unwrap();
        let error = operations_from_document(&document, "legacy").unwrap_err();
        assert!(
            error.contains("unrecognized CLI operation verb \"frob\""),
            "{error}"
        );
    }

    #[test]
    fn names_the_order_invoice_and_amendment_actions() {
        let name = |id: &str, group: &str, method: &str, path: &str| {
            command_action_name(id, group, method, path, "v1").unwrap()
        };
        let cases = [
            (
                "previewAmendment",
                "amendments",
                "post",
                "/orders/{order}/amendments/preview",
                "preview",
            ),
            (
                "pauseOrder",
                "orders",
                "post",
                "/orders/{order}/pause",
                "pause",
            ),
            (
                "resumeOrder",
                "orders",
                "post",
                "/orders/{order}/resume",
                "resume",
            ),
            (
                "deactivateOrder",
                "orders",
                "post",
                "/orders/{order}/deactivate",
                "deactivate",
            ),
            ("endOrder", "orders", "post", "/orders/{order}/end", "end"),
            (
                "finalizeInvoice",
                "invoices",
                "post",
                "/invoices/{invoice}/finalize",
                "finalize",
            ),
            (
                "sendInvoice",
                "invoices",
                "post",
                "/invoices/{invoice}/send",
                "send",
            ),
            (
                "payInvoice",
                "invoices",
                "post",
                "/invoices/{invoice}/pay",
                "pay",
            ),
            (
                "regenerateInvoice",
                "invoices",
                "post",
                "/invoices/{invoice}/regenerate",
                "regenerate",
            ),
            (
                "markInvoiceUncollectible",
                "invoices",
                "post",
                "/invoices/{invoice}/mark-uncollectible",
                "mark-uncollectible",
            ),
            (
                "previewInvoiceFromUsage",
                "invoices",
                "post",
                "/invoices/preview",
                "preview-from-usage",
            ),
            (
                "commitMigration",
                "migrations",
                "post",
                "/migrations/{migration}/commit",
                "commit",
            ),
            (
                "restoreMigration",
                "migrations",
                "post",
                "/migrations/{migration}/restore",
                "restore",
            ),
            (
                "backfillMeterVersion",
                "meters",
                "post",
                "/meters/{meter}/versions/{version}/backfill",
                "backfill-version",
            ),
        ];
        for (id, group, method, path, expected) in cases {
            assert_eq!(name(id, group, method, path), expected, "{id}");
        }
    }

    #[test]
    fn names_a_nested_v1_resource_by_its_verb_alone() {
        let name = |id: &str, group: &str, method: &str, path: &str| {
            command_action_name(id, group, method, path, "v1").unwrap()
        };
        assert_eq!(
            name(
                "createCustomerUnit",
                "customer-units",
                "post",
                "/customers/{customer}/units"
            ),
            "create"
        );
        assert_eq!(
            name(
                "archiveCustomerUnit",
                "customer-units",
                "post",
                "/customers/{customer}/units/{unit}/archive"
            ),
            "archive"
        );
        assert_eq!(
            name(
                "listCustomerAliases",
                "customer-aliases",
                "get",
                "/customers/{customer}/aliases"
            ),
            "list"
        );
        assert_eq!(
            name(
                "unarchiveCustomerAlias",
                "customer-aliases",
                "post",
                "/customers/{customer}/aliases/{alias}/unarchive"
            ),
            "unarchive"
        );
    }

    #[test]
    fn splits_a_server_url() {
        assert_eq!(
            split_url("https://API.paid.ai:443/v1/").unwrap(),
            ("https://api.paid.ai".to_string(), "/v1/".to_string())
        );
        assert_eq!(
            split_url("http://localhost:3001").unwrap(),
            ("http://localhost:3001".to_string(), "/".to_string())
        );
    }
}
