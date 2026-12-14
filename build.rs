#[path = "src/ops.rs"]
#[allow(dead_code)]
mod ops;
#[path = "src/spec.rs"]
#[allow(dead_code)]
mod spec;

use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let spec_path = |relative: &str| {
        let own = manifest_dir.join("openapi").join(relative);
        if own.exists() {
            Some(own)
        } else {
            spec::find_repo_spec(&manifest_dir, relative)
        }
    };
    let legacy_path = spec_path("v2/openapi.yml");
    let v1_path = spec_path("paid-v1/openapi.yml");
    for path in [&legacy_path, &v1_path].into_iter().flatten() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!("cargo:rerun-if-env-changed=PAID_CLI_VERSION");
    let version = std::env::var("PAID_CLI_VERSION")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=PAID_CLI_VERSION={version}");
    println!("cargo:rerun-if-changed=src/spec.rs");
    println!("cargo:rerun-if-changed=src/ops.rs");

    let manifest = ops::OperationManifest {
        legacy: spec::load_legacy(legacy_path.as_deref()).unwrap_or_else(|error| fail(&error)),
        v1: spec::load_dated(v1_path.as_deref()).unwrap_or_else(|error| fail(&error)),
    };
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("operations.json");
    std::fs::write(out, serde_json::to_string(&manifest).unwrap()).unwrap();
}

fn fail(error: &str) -> ! {
    eprintln!("error: {error}");
    std::process::exit(1);
}
