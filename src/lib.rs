pub mod browser;
pub mod matrix_fixtures;
pub mod native_cli;
pub mod native_install;
pub mod native_policy;
mod page_extraction;
pub mod product_mcp;
pub mod provider;
pub mod task_runner;
mod temp_dir;
pub mod tool_contracts;

const DEFAULT_FIND_VARIANT: &str = "wait";

#[cfg(feature = "find-benchmark")]
fn find_variant() -> Option<&'static str> {
    match std::env::var("DECISION_BROWSER_FIND_VARIANT").as_deref() {
        Err(std::env::VarError::NotPresent) => Some(DEFAULT_FIND_VARIANT),
        Ok("all") => Some("all"),
        Ok("baseline") => Some("baseline"),
        Ok("wait") => Some("wait"),
        Ok("tables") => Some("tables"),
        Ok("conditions") => Some("conditions"),
        _ => None,
    }
}

// Only measurement builds may isolate a single change against b49704d.
fn find_change_enabled(change: &str) -> bool {
    #[cfg(feature = "find-benchmark")]
    let variant = find_variant().unwrap_or(DEFAULT_FIND_VARIANT);
    #[cfg(not(feature = "find-benchmark"))]
    let variant = DEFAULT_FIND_VARIANT;
    variant == "all" || variant == change
}

#[test]
#[cfg(not(feature = "find-benchmark"))]
fn find_defaults_to_wait_recovery_only() {
    assert!(find_change_enabled("wait"));
    assert!(!find_change_enabled("tables"));
    assert!(!find_change_enabled("conditions"));
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
