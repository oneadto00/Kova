use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use kova_protocol::rpc::RpcError;
use kova_protocol::security::{NetworkPolicy, RiskLevel, ToolchainStatus};
use kova_protocol::telemetry::{
    RemediationAction, RemediationPlan, RemediationTier, RemediationVerifyAction,
};

use crate::platform::find_executable;
use crate::storage::KernelStorage;

const NETWORK_POLICY_KEY: &str = "network.policy";

/// Manages kernel network/proxy/mirror policy and OS-aware host toolchain discovery.
pub struct NetworkAndToolchainManager {
    kova_home: PathBuf,
    storage: Arc<KernelStorage>,
}

impl NetworkAndToolchainManager {
    pub fn new(kova_home: PathBuf, storage: Arc<KernelStorage>) -> Self {
        Self { kova_home, storage }
    }

    pub fn get_policy(&self) -> Result<NetworkPolicy, RpcError> {
        match self.storage.get_setting(NETWORK_POLICY_KEY)? {
            Some(val) => Ok(serde_json::from_value(val).unwrap_or_default()),
            None => Ok(NetworkPolicy::default()),
        }
    }

    pub fn set_policy(&self, policy: &NetworkPolicy) -> Result<(), RpcError> {
        let val = serde_json::to_value(policy)
            .map_err(|e| RpcError::internal(format!("network policy encode failed: {e}")))?;
        self.storage.set_setting(NETWORK_POLICY_KEY, &val)
    }

    /// Probes host executables across `$KOVA_HOME/runtimes/bin` and host PATH, generating
    /// OS-specific R1 installation guidance whenever a tool is missing.
    pub fn probe_toolchains(&self, tools: &[&str]) -> Vec<ToolchainStatus> {
        tools
            .iter()
            .map(|tool| probe_single_tool(tool, &self.kova_home))
            .collect()
    }
}

fn probe_single_tool(tool: &str, kova_home: &Path) -> ToolchainStatus {
    let (found, portable) = find_executable(tool, kova_home);
    if let Some(path) = found {
        let version = probe_version_string(&path);
        ToolchainStatus {
            tool: tool.to_string(),
            available: true,
            path: Some(path.to_string_lossy().into_owned()),
            version,
            portable_path: portable.map(|p| p.to_string_lossy().into_owned()),
            install_remediation: None,
        }
    } else {
        ToolchainStatus {
            tool: tool.to_string(),
            available: false,
            path: None,
            version: None,
            portable_path: None,
            install_remediation: Some(build_install_remediation(tool)),
        }
    }
}

fn probe_version_string(path: &Path) -> Option<String> {
    let out = Command::new(path).arg("--version").output().ok()?;
    let combined = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    combined
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|s| s.chars().take(120).collect())
}

fn build_install_remediation(tool: &str) -> RemediationPlan {
    let (exe, args, preview) = match std::env::consts::OS {
        "macos" => (
            "brew".to_string(),
            vec!["install".to_string(), tool.to_string()],
            format!("brew install {tool}"),
        ),
        "windows" => (
            "winget".to_string(),
            vec!["install".to_string(), tool.to_string()],
            format!("winget install {tool}"),
        ),
        _ => (
            "sudo".to_string(),
            vec![
                "apt-get".to_string(),
                "install".to_string(),
                "-y".to_string(),
                tool.to_string(),
            ],
            format!("sudo apt-get install -y {tool}"),
        ),
    };

    RemediationPlan {
        id: format!("rem-install-{tool}"),
        tier: RemediationTier::R1,
        risk: RiskLevel::Mutate,
        title: format!("Install missing host tool `{tool}`"),
        description: format!(
            "Tool `{tool}` was not found in $KOVA_HOME/runtimes/bin or host PATH on {}.",
            std::env::consts::OS
        ),
        preview_command: Some(preview),
        affected_resources: vec![format!("toolchain:{tool}")],
        action: RemediationAction::ExecCommand {
            exe,
            args,
            cwd: None,
        },
        verify_action: RemediationVerifyAction::RunCommand {
            exe: tool.to_string(),
            args: vec!["--version".to_string()],
            cwd: None,
        },
    }
}
