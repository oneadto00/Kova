//! Pure data contracts, wire protocol envelopes, Render IR, and MCP budget utilities for Kova v2.
//!
//! This crate intentionally contains zero I/O, OS, database, runtime, or JS-engine dependencies.

pub mod dag;
pub mod manifest;
pub mod mcp;
pub mod render_ir;
pub mod rpc;
pub mod scope;
pub mod security;
pub mod session;
pub mod telemetry;

pub use rpc::PROTOCOL_VERSION;

/// Current Kova package version.
pub const KOVA_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Canonical RPC method names shared across `kovad`, `kova-kernel`, `kova-cli`, and `kova-mcp`.
pub mod methods {
    pub const DAEMON_STATUS: &str = "daemon.status";
    pub const DAEMON_SHUTDOWN: &str = "daemon.shutdown";

    pub const WORKSPACE_OPEN: &str = "workspace.open";
    pub const WORKSPACE_LIST: &str = "workspace.list";
    pub const WORKSPACE_REMOVE: &str = "workspace.remove";
    pub const WORKSPACE_OVERVIEW: &str = "workspace.overview";

    pub const WORKTREE_ADD: &str = "worktree.add";
    pub const WORKTREE_LIST: &str = "worktree.list";
    pub const WORKTREE_REMOVE: &str = "worktree.remove";

    pub const SERVICE_REGISTER: &str = "service.register";
    pub const SERVICE_LIST: &str = "service.list";
    pub const SERVICE_UP: &str = "service.up";
    pub const SERVICE_DOWN: &str = "service.down";
    pub const SERVICE_LOGS: &str = "service.logs";

    pub const JOB_RUN: &str = "job.run";
    pub const JOB_STATUS: &str = "job.status";
    pub const JOB_CANCEL: &str = "job.cancel";
    pub const JOB_RETRY_STEP: &str = "job.retryStep";

    pub const CHECK_REGISTER: &str = "check.register";
    pub const CHECK_LIST: &str = "check.list";
    pub const CHECK_RUN: &str = "check.run";

    pub const PTY_CREATE: &str = "pty.create";
    pub const PTY_LIST: &str = "pty.list";
    pub const PTY_WRITE: &str = "pty.write";
    pub const PTY_RESIZE: &str = "pty.resize";
    pub const PTY_SNAPSHOT: &str = "pty.snapshot";
    pub const PTY_BLOCKS: &str = "pty.blocks";
    pub const PTY_CLOSE: &str = "pty.close";

    pub const QUERY_SESSION_OPEN: &str = "query.session.open";
    pub const QUERY_SESSION_UNLOCK: &str = "query.session.unlock";
    pub const QUERY_SESSION_CLOSE: &str = "query.session.close";
    pub const QUERY_SCHEMA_TREE: &str = "query.schema.tree";
    pub const QUERY_EXECUTE: &str = "query.execute";
    pub const QUERY_EXPLAIN: &str = "query.explain";
    pub const QUERY_FETCH_PAGE: &str = "query.fetch_page";
    pub const QUERY_CANCEL: &str = "query.cancel";
    pub const QUERY_TX: &str = "query.tx";
    pub const QUERY_EXPORT_ARTIFACT: &str = "query.export_artifact";

    pub const CONNECTION_LIST: &str = "connection.list";
    pub const CONNECTION_ADD: &str = "connection.add";
    pub const CONNECTION_TEST: &str = "connection.test";
    pub const CONNECTION_REMOVE: &str = "connection.remove";

    pub const ARTIFACT_LIST: &str = "artifact.list";
    pub const ARTIFACT_GET: &str = "artifact.get";
    pub const ARTIFACT_PREVIEW_URL: &str = "artifact.previewUrl";

    pub const DIAGNOSTIC_LIST: &str = "diagnostic.list";
    pub const DIAGNOSTIC_RESOLVE: &str = "diagnostic.resolve";
    pub const REMEDIATION_LIST: &str = "remediation.list";
    pub const REMEDIATION_APPLY: &str = "remediation.apply";

    pub const DOCTOR_RUN: &str = "doctor.run";

    pub const SECRET_SET: &str = "secret.set";
    pub const SECRET_LIST: &str = "secret.list";
    pub const SECRET_DELETE: &str = "secret.delete";

    pub const APPROVAL_LIST: &str = "approval.list";
    pub const APPROVAL_DECIDE: &str = "approval.decide";

    pub const AUDIT_LIST: &str = "audit.list";

    pub const MODULE_LIST: &str = "module.list";
    pub const MODULE_INSPECT: &str = "module.inspect";
    pub const MODULE_ENABLE: &str = "module.enable";
    pub const MODULE_DISABLE: &str = "module.disable";
    pub const MODULE_DETECT: &str = "module.detect";
    pub const MODULE_RUN_TASK: &str = "module.runTask";
    pub const MODULE_PREVIEW: &str = "module.preview";
    pub const MODULE_DIFF: &str = "module.diff";

    pub const MCP_TOOLS_LIST: &str = "mcp.tools.list";
    pub const MCP_TOOLS_CALL: &str = "mcp.tools.call";
    pub const MCP_OVERVIEW: &str = "mcp.overview";
    pub const MCP_DIAGNOSTICS: &str = "mcp.diagnostics";
    pub const MCP_RUNTIME: &str = "mcp.runtime";
    pub const MCP_TERMINAL: &str = "mcp.terminal";
    pub const MCP_INSPECT: &str = "mcp.inspect";
    pub const MCP_ACTION: &str = "mcp.action";
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::{DependencyCondition, DependencyEdge, HealthProbe};
    use crate::manifest::{ModuleManifest, ModuleRuntimeTier};
    use crate::mcp::{strip_ansi, truncate_utf8_budget};
    use crate::render_ir::{ChartSeries, ChartType, RenderIr};
    use crate::rpc::{
        ClientHello, ClientKind, IpcFrame, RpcError, RpcErrorCode, RpcId, RpcRequest,
    };
    use crate::scope::{EnvTier, ExecutionScope};
    use crate::security::{Capability, RiskLevel};
    use crate::session::{DataTableColumn, DataTablePage};

    #[test]
    fn rpc_frame_roundtrip() {
        let frame = IpcFrame::Hello(ClientHello {
            client_kind: ClientKind::McpAgent,
            protocol_version: PROTOCOL_VERSION.to_string(),
            pid: 4242,
        });
        let raw = serde_json::to_string(&frame).expect("serialize hello");
        assert!(raw.contains("\"clientKind\":\"mcpAgent\""));
        assert!(raw.contains("\"protocolVersion\":\"2.0\""));
        let decoded: IpcFrame = serde_json::from_str(&raw).expect("deserialize hello");
        assert_eq!(frame, decoded);
    }

    #[test]
    fn rpc_request_and_error_roundtrip() {
        let req = RpcRequest::new(
            RpcId::Number(7),
            methods::DAEMON_STATUS,
            serde_json::json!({"verbose": true}),
        );
        let raw = serde_json::to_string(&req).expect("serialize request");
        let parsed: RpcRequest = serde_json::from_str(&raw).expect("deserialize request");
        assert_eq!(req, parsed);

        let err = RpcError::approval_required("Needs approval", "apr-123");
        assert_eq!(err.code, RpcErrorCode::ApprovalRequired);
        assert_eq!(err.code.jsonrpc_code(), -32002);
    }

    #[test]
    fn scope_and_env_tier_rules() {
        let scope = ExecutionScope::Worktree {
            project_id: "proj-1".into(),
            worktree_id: "wt-feat".into(),
        };
        assert_eq!(scope.scope_key(), "worktree:proj-1:wt-feat");
        assert!(!EnvTier::Local.is_read_only_default());
        assert!(!EnvTier::Dev.is_read_only_default());
        assert!(EnvTier::Staging.is_read_only_default());
        assert!(EnvTier::Prod.is_read_only_default());
    }

    #[test]
    fn dag_and_manifest_roundtrip() {
        let edge = DependencyEdge {
            from: "db".into(),
            to: "api".into(),
            condition: DependencyCondition::Ready,
        };
        let probe = HealthProbe::Http {
            url: "http://127.0.0.1:8080/health".into(),
            expected_status: 200,
            timeout_ms: 1500,
        };
        assert_eq!(
            serde_json::from_str::<DependencyEdge>(&serde_json::to_string(&edge).unwrap()).unwrap(),
            edge
        );
        assert_eq!(
            serde_json::from_str::<HealthProbe>(&serde_json::to_string(&probe).unwrap()).unwrap(),
            probe
        );

        let manifest = ModuleManifest {
            id: "test-mod".into(),
            name: "Test Module".into(),
            version: "0.1.0".into(),
            description: "Fixture".into(),
            runtime: ModuleRuntimeTier::L3Sidecar,
            runtime_config: Default::default(),
            capabilities: vec![Capability::QueryDriver, Capability::McpExpose],
            contributions: Default::default(),
        };
        let encoded = serde_json::to_string(&manifest).unwrap();
        let decoded: ModuleManifest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(manifest, decoded);
        assert_eq!(RiskLevel::Read.as_str(), "read");
    }

    #[test]
    fn render_ir_variants_serialize() {
        let table = RenderIr::DataTable {
            title: Some("Rows".into()),
            page: DataTablePage {
                columns: vec![DataTableColumn {
                    name: "id".into(),
                    data_type: "int".into(),
                    nullable: false,
                }],
                rows: vec![vec![serde_json::json!(1)]],
                next_cursor: None,
                total_hint: Some(1),
                truncated: false,
            },
            sortable: true,
            filterable: true,
        };
        let chart = RenderIr::ChartSpec {
            title: "Latency".into(),
            chart_type: ChartType::Line,
            x_label: Some("t".into()),
            y_label: Some("ms".into()),
            series: vec![ChartSeries {
                name: "p95".into(),
                points: vec![(serde_json::json!("12:00"), 12.5)],
            }],
        };
        assert!(serde_json::to_string(&table)
            .unwrap()
            .contains("\"kind\":\"dataTable\""));
        assert!(serde_json::to_string(&chart)
            .unwrap()
            .contains("\"kind\":\"chartSpec\""));
    }

    #[test]
    fn ansi_stripping_handles_csi_and_osc() {
        let dirty = "\x1b]133;A\x07\x1b[1;32m✔\x1b[0m \x1b]7;file://host/tmp\x1b\\hello world\x1b[31m!\x1b[0m";
        assert_eq!(strip_ansi(dirty), "✔ hello world!");
    }

    #[test]
    fn utf8_budget_never_splits_multibyte_chars() {
        let text = "你好世界🚀测试文本".repeat(50);
        for budget in [0, 1, 2, 3, 4, 15, 48, 64, 128] {
            let (out, truncated) = truncate_utf8_budget(&text, budget);
            assert!(truncated);
            assert!(
                out.len() <= budget,
                "out.len()={} exceeded budget={}",
                out.len(),
                budget
            );
            assert!(std::str::from_utf8(out.as_bytes()).is_ok());
        }

        let short = "hello 世界";
        let (out, truncated) = truncate_utf8_budget(short, short.len());
        assert!(!truncated);
        assert_eq!(out, short);
    }
}
