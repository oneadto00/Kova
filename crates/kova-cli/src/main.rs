use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use kova_ipc::{default_kova_home, IpcClient, IpcEndpoint, IpcError, SpawnConfig};
use kova_protocol::methods;
use kova_protocol::rpc::{ClientKind, RpcErrorCode};
use kova_protocol::scope::{EnvTier, ExecutionScope};
use kova_protocol::session::{ExportFormat, QuerySessionMode};
use kova_protocol::KOVA_VERSION;
use serde_json::{json, Value};

/// Unified exit codes mandated by Kova v2 CLI specification:
/// 0 = success, 1 = execution failure, 2 = invalid params/config,
/// 3 = approval required / read-only locked, 4 = partial success.
const EXIT_OK: u8 = 0;
const EXIT_FAILURE: u8 = 1;
const EXIT_INVALID_PARAMS: u8 = 2;
const EXIT_APPROVAL_OR_LOCKED: u8 = 3;
const EXIT_PARTIAL: u8 = 4;

#[derive(Debug, Parser)]
#[command(name = "kova", version = KOVA_VERSION, about = "Kova v2 engineering control plane CLI")]
struct Cli {
    /// Emit machine-readable JSON output to stdout.
    #[arg(long, global = true)]
    json: bool,

    /// Override KOVA_HOME directory.
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    /// Override daemon IPC socket/pipe endpoint.
    #[arg(long, global = true)]
    socket: Option<String>,

    /// Explicit path to `kovad` binary for auto-spawn.
    #[arg(long, global = true)]
    daemon_bin: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    Daemon {
        #[command(subcommand)]
        action: DaemonCmd,
    },
    Workspace {
        #[command(subcommand)]
        action: WorkspaceCmd,
    },
    Service {
        #[command(subcommand)]
        action: ServiceCmd,
    },
    /// Execute a module task or pipeline (`<module>:<task>`).
    Run {
        target: String,
        #[arg(long = "input", value_name = "KEY=VAL")]
        inputs: Vec<String>,
        #[arg(long = "input-json")]
        input_json: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        worktree: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliEnvTier::Local)]
        env: CliEnvTier,
        #[arg(long)]
        approval_id: Option<String>,
    },
    /// Execute registered checks / test suites.
    Check {
        target: Option<String>,
        #[arg(long)]
        failed_only: bool,
    },
    /// Run environment, toolchain, service, and diagnostic health check.
    Doctor,
    /// Inspect and apply R1/R2/R3 remediations.
    Fix {
        #[command(subcommand)]
        action: FixCmd,
    },
    /// Manage first-class database and remote connections.
    Connection {
        #[command(subcommand)]
        action: ConnectionCmd,
    },
    /// Interactive governed database query console commands.
    Db {
        #[command(subcommand)]
        action: DbCmd,
    },
    /// Manage zero-plaintext Secret Vault keys.
    Secret {
        #[command(subcommand)]
        action: SecretCmd,
    },
    /// Manage L1/L2/L3 Kova modules.
    Module {
        #[command(subcommand)]
        action: ModuleCmd,
    },
    /// Manage parallel worktree scopes registered with the daemon.
    Worktree {
        #[command(subcommand)]
        action: WorktreeCmd,
    },
    /// Inspect tracked artifacts and signed read-only preview URLs.
    Artifact {
        #[command(subcommand)]
        action: ArtifactCmd,
    },
    /// Manage pending SafetyGate approval requests.
    Approval {
        #[command(subcommand)]
        action: ApprovalCmd,
    },
    /// Inspect redacted operation audit log.
    Audit {
        #[command(subcommand)]
        action: AuditCmd,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonCmd {
    Status,
    Start,
    Stop,
}

#[derive(Debug, Subcommand)]
enum WorkspaceCmd {
    Open { path: PathBuf },
    List,
    Remove { id: String },
    Overview { id: Option<String> },
}

#[derive(Debug, Subcommand)]
enum ServiceCmd {
    List,
    Up {
        id: Option<String>,
    },
    Down {
        id: Option<String>,
    },
    Logs {
        id: String,
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: u64,
    },
}

#[derive(Debug, Subcommand)]
enum FixCmd {
    List,
    Apply {
        remediation_id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        approval_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliEnvTier {
    Local,
    Dev,
    Staging,
    Prod,
}

impl From<CliEnvTier> for EnvTier {
    fn from(v: CliEnvTier) -> Self {
        match v {
            CliEnvTier::Local => EnvTier::Local,
            CliEnvTier::Dev => EnvTier::Dev,
            CliEnvTier::Staging => EnvTier::Staging,
            CliEnvTier::Prod => EnvTier::Prod,
        }
    }
}

#[derive(Debug, Subcommand)]
enum ConnectionCmd {
    List,
    Add {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        name: String,
        #[arg(long)]
        driver: String,
        #[arg(long, value_enum, default_value_t = CliEnvTier::Local)]
        env: CliEnvTier,
        #[arg(long = "config", value_name = "KEY=VAL")]
        config: Vec<String>,
        #[arg(long = "secret-ref")]
        secret_refs: Vec<String>,
    },
    Test {
        id: String,
    },
    Remove {
        id: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Csv,
    Json,
    Markdown,
}

impl From<CliExportFormat> for ExportFormat {
    fn from(v: CliExportFormat) -> Self {
        match v {
            CliExportFormat::Csv => ExportFormat::Csv,
            CliExportFormat::Json => ExportFormat::Json,
            CliExportFormat::Markdown => ExportFormat::Markdown,
        }
    }
}

#[derive(Debug, Subcommand)]
enum DbCmd {
    Query {
        connection_id: String,
        sql: String,
        #[arg(long)]
        read_only: bool,
        #[arg(long)]
        approval_id: Option<String>,
        #[arg(long, value_enum)]
        export: Option<CliExportFormat>,
    },
    Schema {
        connection_id: String,
        #[arg(long)]
        parent: Option<String>,
    },
    Explain {
        connection_id: String,
        sql: String,
    },
}

#[derive(Debug, Subcommand)]
enum SecretCmd {
    Set {
        key: String,
        /// Optional value (if omitted, reads from stdin cleanly without echo assumptions).
        #[arg(long)]
        value: Option<String>,
    },
    List,
    Delete {
        key: String,
    },
}

#[derive(Debug, Subcommand)]
enum ModuleCmd {
    List,
    Inspect {
        id: String,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Detect {
        path: PathBuf,
    },
    Preview {
        path: String,
        #[arg(long)]
        mime: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    Diff {
        #[arg(long)]
        left_json: String,
        #[arg(long)]
        right_json: String,
        #[arg(long)]
        mime: Option<String>,
        #[arg(long)]
        ext: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum WorktreeCmd {
    List {
        #[arg(long)]
        project: Option<String>,
    },
    Add {
        #[arg(long)]
        project: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        branch: String,
        #[arg(long)]
        path: PathBuf,
    },
    Remove {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum ArtifactCmd {
    List {
        #[arg(long, default_value_t = 50)]
        limit: u64,
    },
    Get {
        id: String,
    },
    PreviewUrl {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum ApprovalCmd {
    List {
        #[arg(long)]
        all: bool,
    },
    Decide {
        approval_id: String,
        #[arg(long)]
        approve: bool,
    },
}

#[derive(Debug, Subcommand)]
enum AuditCmd {
    List {
        #[arg(long, default_value_t = 50)]
        limit: u64,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let json_mode = cli.json;
    match execute(cli).await {
        Ok((code, payload)) => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                );
            } else {
                render_human(&payload);
            }
            ExitCode::from(code)
        }
        Err((code, message, detail)) => {
            if json_mode {
                let err_obj = json!({
                    "error": message,
                    "exitCode": code,
                    "detail": detail,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&err_obj).unwrap_or_else(|_| "{}".into())
                );
            } else {
                eprintln!("error: {message}");
            }
            ExitCode::from(code)
        }
    }
}

fn spawn_config(cli: &Cli) -> SpawnConfig {
    let kova_home = cli.home.clone().unwrap_or_else(default_kova_home);
    let endpoint = match &cli.socket {
        Some(raw) => IpcEndpoint::from_override(raw),
        None => IpcEndpoint::default_for_home(&kova_home),
    };
    SpawnConfig {
        kova_home,
        endpoint,
        daemon_bin: cli.daemon_bin.clone(),
        startup_timeout: Duration::from_secs(10),
    }
}

async fn connect_client(cli: &Cli, auto_spawn: bool) -> Result<IpcClient, (u8, String, Value)> {
    let cfg = spawn_config(cli);
    let res = if auto_spawn {
        IpcClient::connect_or_spawn(ClientKind::CliInteractive, cfg).await
    } else {
        IpcClient::connect(cfg.endpoint, ClientKind::CliInteractive).await
    };
    res.map_err(map_ipc_error)
}

async fn execute(cli: Cli) -> Result<(u8, Value), (u8, String, Value)> {
    match &cli.command {
        Commands::Daemon { action } => match action {
            DaemonCmd::Status => match connect_client(&cli, false).await {
                Ok(client) => {
                    let res = client
                        .call(methods::DAEMON_STATUS, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, json!({ "running": true, "status": res })))
                }
                Err(_) => Ok((EXIT_OK, json!({ "running": false }))),
            },
            DaemonCmd::Start => {
                let client = connect_client(&cli, true).await?;
                let res = client
                    .call(methods::DAEMON_STATUS, json!({}))
                    .await
                    .map_err(map_ipc_error)?;
                Ok((EXIT_OK, json!({ "started": true, "status": res })))
            }
            DaemonCmd::Stop => {
                let client = connect_client(&cli, false).await?;
                let res = client
                    .call(methods::DAEMON_SHUTDOWN, json!({}))
                    .await
                    .map_err(map_ipc_error)?;
                Ok((EXIT_OK, res))
            }
        },
        Commands::Workspace { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                WorkspaceCmd::Open { path } => {
                    let res = client
                        .call(
                            methods::WORKSPACE_OPEN,
                            json!({ "path": path.to_string_lossy() }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                WorkspaceCmd::List => {
                    let res = client
                        .call(methods::WORKSPACE_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                WorkspaceCmd::Remove { id } => {
                    let res = client
                        .call(methods::WORKSPACE_REMOVE, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                WorkspaceCmd::Overview { id } => {
                    let params = match id {
                        Some(pid) => json!({ "scope": { "kind": "project", "projectId": pid } }),
                        None => json!({}),
                    };
                    let res = client
                        .call(methods::WORKSPACE_OVERVIEW, params)
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Service { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                ServiceCmd::List => {
                    let res = client
                        .call(methods::SERVICE_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ServiceCmd::Up { id } => {
                    let res = client
                        .call(methods::SERVICE_UP, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ServiceCmd::Down { id } => {
                    let res = client
                        .call(methods::SERVICE_DOWN, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ServiceCmd::Logs { id, lines } => {
                    let res = client
                        .call(methods::SERVICE_LOGS, json!({ "id": id, "limit": lines }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Run {
            target,
            inputs,
            input_json,
            project,
            worktree,
            cwd,
            env,
            approval_id,
        } => {
            let Some((module_id, task_id)) = target.split_once(':') else {
                return Err((
                    EXIT_INVALID_PARAMS,
                    format!("invalid task target `{target}`: expected `<module>:<task>`"),
                    Value::Null,
                ));
            };
            let mut input_val = if let Some(raw) = input_json {
                serde_json::from_str::<Value>(raw).map_err(|e| {
                    (
                        EXIT_INVALID_PARAMS,
                        format!("invalid --input-json payload: {e}"),
                        Value::Null,
                    )
                })?
            } else {
                Value::Object(serde_json::Map::new())
            };
            let kv_map = parse_kv_pairs(inputs)?;
            if let Some(obj) = input_val.as_object_mut() {
                for (k, v) in kv_map {
                    obj.insert(k, v);
                }
            }
            let scope = build_scope(project.as_deref(), worktree.as_deref(), cwd.as_deref());
            let env_tier: EnvTier = (*env).into();
            let client = connect_client(&cli, true).await?;
            let res = client
                .call(
                    methods::MODULE_RUN_TASK,
                    json!({
                        "moduleId": module_id,
                        "taskId": task_id,
                        "scope": scope,
                        "envTier": env_tier,
                        "input": input_val,
                        "approvalId": approval_id,
                    }),
                )
                .await
                .map_err(map_ipc_error)?;
            Ok((EXIT_OK, res))
        }
        Commands::Check {
            target,
            failed_only,
        } => {
            let client = connect_client(&cli, true).await?;
            let res = client
                .call(
                    methods::CHECK_RUN,
                    json!({ "id": target, "failedOnly": failed_only }),
                )
                .await
                .map_err(map_ipc_error)?;

            let mut any_failed = false;
            let mut any_passed = false;
            if let Some(arr) = res.get("reports").and_then(|v| v.as_array()) {
                for rep in arr {
                    let failed = rep.get("failed").and_then(|v| v.as_u64()).unwrap_or(0);
                    let passed = rep.get("passed").and_then(|v| v.as_u64()).unwrap_or(0);
                    if failed > 0 {
                        any_failed = true;
                    }
                    if passed > 0 {
                        any_passed = true;
                    }
                }
            }
            let code = if any_failed && any_passed {
                EXIT_PARTIAL
            } else if any_failed {
                EXIT_FAILURE
            } else {
                EXIT_OK
            };
            Ok((code, res))
        }
        Commands::Doctor => {
            let client = connect_client(&cli, true).await?;
            let res = client
                .call(methods::DOCTOR_RUN, json!({}))
                .await
                .map_err(map_ipc_error)?;
            Ok((EXIT_OK, res))
        }
        Commands::Fix { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                FixCmd::List => {
                    let res = client
                        .call(methods::REMEDIATION_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                FixCmd::Apply {
                    remediation_id,
                    yes,
                    approval_id,
                } => {
                    if !yes {
                        if !io::stdin().is_terminal() {
                            return Err((
                                EXIT_APPROVAL_OR_LOCKED,
                                "interactive confirmation required; pass --yes or run in a TTY"
                                    .to_string(),
                                Value::Null,
                            ));
                        }
                        eprint!("Apply remediation `{remediation_id}`? [y/N]: ");
                        let _ = io::stderr().flush();
                        let mut answer = String::new();
                        let _ = io::stdin().read_line(&mut answer);
                        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                            return Err((
                                EXIT_APPROVAL_OR_LOCKED,
                                "remediation aborted by user".to_string(),
                                Value::Null,
                            ));
                        }
                    }

                    let res = client
                        .call(
                            methods::REMEDIATION_APPLY,
                            json!({
                                "remediationId": remediation_id,
                                "approvalId": approval_id,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Connection { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                ConnectionCmd::List => {
                    let res = client
                        .call(methods::CONNECTION_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ConnectionCmd::Add {
                    id,
                    name,
                    driver,
                    env,
                    config,
                    secret_refs,
                } => {
                    let cfg_map = parse_kv_pairs(config)?;
                    let env_tier: EnvTier = (*env).into();
                    let res = client
                        .call(
                            methods::CONNECTION_ADD,
                            json!({
                                "id": id,
                                "name": name,
                                "driver": driver,
                                "envTier": env_tier,
                                "config": cfg_map,
                                "secretRefs": secret_refs,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ConnectionCmd::Test { id } => {
                    let res = client
                        .call(methods::CONNECTION_TEST, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ConnectionCmd::Remove { id } => {
                    let res = client
                        .call(methods::CONNECTION_REMOVE, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Db { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                DbCmd::Query {
                    connection_id,
                    sql,
                    read_only,
                    approval_id,
                    export,
                } => {
                    let mode = if *read_only {
                        QuerySessionMode::ReadOnly
                    } else {
                        QuerySessionMode::ReadWrite
                    };
                    let sess = client
                        .call(
                            methods::QUERY_SESSION_OPEN,
                            json!({
                                "connectionId": connection_id,
                                "mode": mode,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    let session_id = sess
                        .get("sessionId")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();

                    let exec_res = client
                        .call(
                            methods::QUERY_EXECUTE,
                            json!({
                                "sessionId": session_id,
                                "statement": sql,
                                "opts": { "readOnlyGuard": read_only },
                                "approvalId": approval_id,
                            }),
                        )
                        .await;
                    let mut final_res = match exec_res {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = client
                                .call(
                                    methods::QUERY_SESSION_CLOSE,
                                    json!({ "sessionId": session_id }),
                                )
                                .await;
                            return Err(map_ipc_error(e));
                        }
                    };
                    if let Some(fmt) = export {
                        if let Some(exec_id) = final_res.get("executionId").and_then(|v| v.as_str())
                        {
                            let export_fmt: ExportFormat = (*fmt).into();
                            let art = client
                                .call(
                                    methods::QUERY_EXPORT_ARTIFACT,
                                    json!({ "executionId": exec_id, "format": export_fmt }),
                                )
                                .await
                                .map_err(map_ipc_error)?;
                            if let Some(obj) = final_res.as_object_mut() {
                                obj.insert("exportedArtifact".to_string(), art);
                            }
                        }
                    }
                    let _ = client
                        .call(
                            methods::QUERY_SESSION_CLOSE,
                            json!({ "sessionId": session_id }),
                        )
                        .await;
                    Ok((EXIT_OK, final_res))
                }
                DbCmd::Schema {
                    connection_id,
                    parent,
                } => {
                    let sess = client
                        .call(
                            methods::QUERY_SESSION_OPEN,
                            json!({
                                "connectionId": connection_id,
                                "mode": QuerySessionMode::ReadOnly,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    let session_id = sess
                        .get("sessionId")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let tree = client
                        .call(
                            methods::QUERY_SCHEMA_TREE,
                            json!({ "sessionId": session_id, "parentNode": parent }),
                        )
                        .await;
                    let _ = client
                        .call(
                            methods::QUERY_SESSION_CLOSE,
                            json!({ "sessionId": session_id }),
                        )
                        .await;
                    Ok((EXIT_OK, tree.map_err(map_ipc_error)?))
                }
                DbCmd::Explain { connection_id, sql } => {
                    let sess = client
                        .call(
                            methods::QUERY_SESSION_OPEN,
                            json!({
                                "connectionId": connection_id,
                                "mode": QuerySessionMode::ReadOnly,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    let session_id = sess
                        .get("sessionId")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let plan = client
                        .call(
                            methods::QUERY_EXPLAIN,
                            json!({ "sessionId": session_id, "statement": sql }),
                        )
                        .await;
                    let _ = client
                        .call(
                            methods::QUERY_SESSION_CLOSE,
                            json!({ "sessionId": session_id }),
                        )
                        .await;
                    Ok((EXIT_OK, plan.map_err(map_ipc_error)?))
                }
            }
        }
        Commands::Secret { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                SecretCmd::Set { key, value } => {
                    let secret_val = match value {
                        Some(v) => v.clone(),
                        None => {
                            let mut buf = String::new();
                            io::stdin()
                                .read_to_string(&mut buf)
                                .map_err(|e| (EXIT_INVALID_PARAMS, e.to_string(), Value::Null))?;
                            buf.trim_end_matches(&['\r', '\n'][..]).to_string()
                        }
                    };
                    if secret_val.is_empty() {
                        return Err((
                            EXIT_INVALID_PARAMS,
                            "secret value must not be empty".to_string(),
                            Value::Null,
                        ));
                    }
                    let res = client
                        .call(
                            methods::SECRET_SET,
                            json!({ "key": key, "value": secret_val }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                SecretCmd::List => {
                    let res = client
                        .call(methods::SECRET_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                SecretCmd::Delete { key } => {
                    let res = client
                        .call(methods::SECRET_DELETE, json!({ "key": key }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Module { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                ModuleCmd::List => {
                    let res = client
                        .call(methods::MODULE_LIST, json!({}))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Inspect { id } => {
                    let res = client
                        .call(methods::MODULE_INSPECT, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Enable { id } => {
                    let res = client
                        .call(methods::MODULE_ENABLE, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Disable { id } => {
                    let res = client
                        .call(methods::MODULE_DISABLE, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Detect { path } => {
                    let res = client
                        .call(
                            methods::MODULE_DETECT,
                            json!({ "path": path.to_string_lossy() }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Preview {
                    path,
                    mime,
                    project,
                    cwd,
                } => {
                    let scope = build_scope(project.as_deref(), None, cwd.as_deref());
                    let res = client
                        .call(
                            methods::MODULE_PREVIEW,
                            json!({ "scope": scope, "path": path, "mime": mime }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ModuleCmd::Diff {
                    left_json,
                    right_json,
                    mime,
                    ext,
                    project,
                    cwd,
                } => {
                    let left: Value = serde_json::from_str(left_json).map_err(|e| {
                        (
                            EXIT_INVALID_PARAMS,
                            format!("invalid --left-json: {e}"),
                            Value::Null,
                        )
                    })?;
                    let right: Value = serde_json::from_str(right_json).map_err(|e| {
                        (
                            EXIT_INVALID_PARAMS,
                            format!("invalid --right-json: {e}"),
                            Value::Null,
                        )
                    })?;
                    let scope = build_scope(project.as_deref(), None, cwd.as_deref());
                    let res = client
                        .call(
                            methods::MODULE_DIFF,
                            json!({
                                "scope": scope,
                                "left": left,
                                "right": right,
                                "mime": mime,
                                "ext": ext,
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Worktree { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                WorktreeCmd::List { project } => {
                    let res = client
                        .call(methods::WORKTREE_LIST, json!({ "projectId": project }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                WorktreeCmd::Add {
                    project,
                    name,
                    branch,
                    path,
                } => {
                    let res = client
                        .call(
                            methods::WORKTREE_ADD,
                            json!({
                                "projectId": project,
                                "name": name,
                                "branch": branch,
                                "path": path.to_string_lossy(),
                            }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                WorktreeCmd::Remove { id } => {
                    let res = client
                        .call(methods::WORKTREE_REMOVE, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Artifact { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                ArtifactCmd::List { limit } => {
                    let res = client
                        .call(methods::ARTIFACT_LIST, json!({ "limit": limit }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ArtifactCmd::Get { id } => {
                    let res = client
                        .call(methods::ARTIFACT_GET, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ArtifactCmd::PreviewUrl { id } => {
                    let res = client
                        .call(methods::ARTIFACT_PREVIEW_URL, json!({ "id": id }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Approval { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                ApprovalCmd::List { all } => {
                    let res = client
                        .call(methods::APPROVAL_LIST, json!({ "pendingOnly": !all }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
                ApprovalCmd::Decide {
                    approval_id,
                    approve,
                } => {
                    let res = client
                        .call(
                            methods::APPROVAL_DECIDE,
                            json!({ "approvalId": approval_id, "approve": approve }),
                        )
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
        Commands::Audit { action } => {
            let client = connect_client(&cli, true).await?;
            match action {
                AuditCmd::List { limit } => {
                    let res = client
                        .call(methods::AUDIT_LIST, json!({ "limit": limit }))
                        .await
                        .map_err(map_ipc_error)?;
                    Ok((EXIT_OK, res))
                }
            }
        }
    }
}

fn build_scope(
    project: Option<&str>,
    worktree: Option<&str>,
    cwd: Option<&std::path::Path>,
) -> ExecutionScope {
    match (project, worktree) {
        (Some(pid), Some(wid)) => ExecutionScope::Worktree {
            project_id: pid.to_string(),
            worktree_id: wid.to_string(),
        },
        (Some(pid), None) => ExecutionScope::Project {
            project_id: pid.to_string(),
        },
        _ => ExecutionScope::Global {
            cwd: cwd.map(|p| p.to_string_lossy().into_owned()),
        },
    }
}

fn parse_kv_pairs(pairs: &[String]) -> Result<BTreeMap<String, Value>, (u8, String, Value)> {
    let mut map = BTreeMap::new();
    for pair in pairs {
        let Some((k, v)) = pair.split_once('=') else {
            return Err((
                EXIT_INVALID_PARAMS,
                format!("invalid key=value pair `{pair}`"),
                Value::Null,
            ));
        };
        map.insert(k.to_string(), Value::String(v.to_string()));
    }
    Ok(map)
}

fn map_ipc_error(err: IpcError) -> (u8, String, Value) {
    match err {
        IpcError::Rpc(rpc_err) => {
            let code = match rpc_err.code {
                RpcErrorCode::InvalidParams => EXIT_INVALID_PARAMS,
                RpcErrorCode::ApprovalRequired | RpcErrorCode::ReadOnlyLocked => {
                    EXIT_APPROVAL_OR_LOCKED
                }
                RpcErrorCode::Unauthorized
                | RpcErrorCode::NotFound
                | RpcErrorCode::Conflict
                | RpcErrorCode::Timeout
                | RpcErrorCode::Internal => EXIT_FAILURE,
            };
            (code, rpc_err.message, rpc_err.data.unwrap_or(Value::Null))
        }
        other => (EXIT_FAILURE, other.to_string(), Value::Null),
    }
}

fn render_human(val: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
    );
}
