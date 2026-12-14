use std::path::PathBuf;

use crate::ops::OperationManifest;
use crate::spec;

const EMBEDDED: &str = include_str!(concat!(env!("OUT_DIR"), "/operations.json"));

pub fn load() -> anyhow::Result<OperationManifest> {
    let mut manifest: OperationManifest = serde_json::from_str(EMBEDDED)?;
    if let Some(path) = override_path("PAID_OPENAPI_SPEC") {
        manifest.legacy = spec::load_legacy(Some(&path)).map_err(anyhow::Error::msg)?;
    }
    if let Some(path) = override_path("PAID_OPENAPI_V1_SPEC") {
        manifest.v1 = spec::load_dated(Some(&path)).map_err(anyhow::Error::msg)?;
    }
    Ok(manifest)
}

fn override_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var(name).ok()?;
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    std::path::absolute(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_tree_matches_the_snapshot() {
        let manifest: OperationManifest = serde_json::from_str(EMBEDDED).unwrap();
        let tree: String = manifest
            .v1
            .operations
            .iter()
            .chain(&manifest.legacy.operations)
            .map(|op| format!("paid {}  {} {}\n", op.invocation_name(), op.method, op.path))
            .collect();
        let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("snapshots/command-tree.txt");
        if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
            std::fs::write(&file, &tree).unwrap();
        }
        let saved = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(
            saved == tree,
            "The commands changed. If that's intended, run UPDATE_SNAPSHOTS=1 cargo test and commit {}.",
            file.display()
        );
    }
}
