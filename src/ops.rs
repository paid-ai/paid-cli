use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CliParameter {
    pub name: String,
    #[serde(rename = "in")]
    pub location: String,
    pub required: bool,
    pub description: String,
    pub schema_type: String,
    pub enum_values: Vec<Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CliSchemaField {
    pub path: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub requirement: String,
    pub description: String,
    pub enum_values: Vec<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_description: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub default_value: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub example: Option<Value>,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CliOperation {
    pub api: String,
    pub operation_id: String,
    pub command_name: String,
    pub command_path: Vec<String>,
    pub flat_command_name: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    pub description: String,
    pub tags: Vec<String>,
    pub parameters: Vec<CliParameter>,
    pub has_json_body: bool,
    pub request_body_required: bool,
    pub request_body_schema_name: String,
    pub request_body_schema_fields: Vec<CliSchemaField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_query_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beta: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graduated_beta: Option<String>,
}

impl CliOperation {
    pub fn is_v1(&self) -> bool {
        self.api == "v1"
    }

    pub fn invocation_name(&self) -> String {
        if self.api == "legacy" {
            format!("legacy {}", self.command_name)
        } else {
            self.command_name.clone()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoadedOpenApi {
    pub default_base_url: String,
    pub operations: Vec<CliOperation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoadedDatedOpenApi {
    pub default_base_url: String,
    pub path_prefix: String,
    pub version: String,
    pub operations: Vec<CliOperation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OperationManifest {
    pub legacy: LoadedOpenApi,
    pub v1: LoadedDatedOpenApi,
}
