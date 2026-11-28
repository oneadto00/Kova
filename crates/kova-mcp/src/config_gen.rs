use kova_kernel::{generate_mcp_client_config, KernelResult, McpClientConfig};

/// Generates client-specific MCP configuration using the current executable path
/// (or a user-supplied override binary path).
pub fn build_client_config(
    client: &str,
    binary_override: Option<&str>,
) -> KernelResult<McpClientConfig> {
    let resolved_bin = match binary_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => p.to_string(),
        None => std::env::current_exe()
            .ok()
            .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "kova-mcp".to_string()),
    };
    generate_mcp_client_config(client, &resolved_bin)
}
