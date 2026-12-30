pub mod browser;
pub mod matrix_fixtures;
pub mod native_cli;
pub mod native_install;
pub mod native_policy;
mod page_extraction;
pub mod product_mcp;
pub mod provider;
pub mod task_runner;
pub mod tool_contracts;

// Only measurement builds may isolate a single change against b49704d.
fn find_change_enabled(change: &str) -> bool {
    #[cfg(feature = "find-benchmark")]
    if let Ok(variant) = std::env::var("DECISION_BROWSER_FIND_VARIANT") {
        return variant == "all" || variant == change;
    }
    #[cfg(not(feature = "find-benchmark"))]
    let _ = change;
    true
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
