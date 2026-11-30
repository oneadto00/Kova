// 100% synchronized TypeScript contract layer matching `crates/kova-protocol/src/*.rs`
// and `crates/kova-kernel/src/lib.rs` (zero drift).

export type JsonValue =
  | null
  | boolean
  | number
  | string
  | JsonValue[]
  | { [key: string]: JsonValue };

// --- Scope, Workspace, Worktree, Connection, Artifact (scope.rs) ---

export type ExecutionScope =
  | { kind: "project"; projectId: string }
  | { kind: "worktree"; projectId: string; worktreeId: string }
  | { kind: "global"; cwd?: string };

export type EnvTier = "local" | "dev" | "staging" | "prod";

export type ConnectionHealth = "unknown" | "healthy" | "unreachable";

export interface WorkspaceRecord {
  id: string;
  name: string;
  rootPath: string;
  openedAt: number;
  lastActiveAt: number;
  tags: string[];
}

export interface WorktreeRecord {
  id: string;
  projectId: string;
  name: string;
  branch: string;
  path: string;
  createdAt: number;
}

export interface ConnectionRecord {
  id: string;
  name: string;
  driver: string;
  envTier: EnvTier;
  health: ConnectionHealth;
  configRedacted: Record<string, JsonValue>;
  secretRefs: string[];
  tags: string[];
  discoveredFrom?: string;
  allowProdDestructive: boolean;
  mcpAuthorizedProdRead: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface ArtifactRecord {
  id: string;
  scope: ExecutionScope;
  kind: string;
  mime: string;
  path: string;
  sizeBytes: number;
  producerOpId: string;
  createdAt: number;
  metadata: Record<string, JsonValue>;
}

// --- RPC & Errors (rpc.rs) ---

export type ClientKind = "desktopTrusted" | "cliInteractive" | "mcpAgent";

export type RpcErrorCode =
  | "invalidParams"
  | "unauthorized"
  | "approvalRequired"
  | "readOnlyLocked"
  | "notFound"
  | "conflict"
  | "timeout"
  | "internal";

export interface RpcCallError {
  kind: "rpc" | "ipc";
  code: RpcErrorCode | string;
  message: string;
  data?: JsonValue;
}

// --- DAG: Services, Jobs/Pipelines, Checks (dag.rs) ---

export type DependencyCondition = "started" | "ready" | "completed";

export interface DependencyEdge {
  from: string;
  to: string;
  condition: DependencyCondition;
}

export type HealthProbe =
  | { kind: "tcp"; host: string; port: number; timeoutMs?: number }
  | { kind: "http"; url: string; expectedStatus?: number; timeoutMs?: number }
  | { kind: "logRegex"; pattern: string }
  | { kind: "containerHealth"; containerIdOrName: string };

export type ServiceState = "stopped" | "starting" | "running" | "stopping" | "failed";
export type HealthState = "unknown" | "passing" | "failing";

export interface PortOwnerInfo {
  port: number;
  pid?: number;
  processName?: string;
  containerId?: string;
  commandLine?: string;
}

export interface ServiceSpec {
  id: string;
  name: string;
  scope?: ExecutionScope;
  exe: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  secretRefs?: string[];
  ports?: number[];
  dependencies?: DependencyEdge[];
  healthProbe?: HealthProbe;
  autoRestart?: boolean;
  stopTimeoutMs?: number;
}

export interface ServiceRuntimeStatus {
  specId: string;
  name: string;
  state: ServiceState;
  health: HealthState;
  pid?: number;
  ports: number[];
  portConflicts: PortOwnerInfo[];
  startedAt?: number;
  lastError?: string;
}

export interface JobArtifactSpec {
  path: string;
  kind: string;
  mime: string;
}

export interface JobStepSpec {
  id: string;
  name: string;
  exe: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  secretRefs?: string[];
  dependsOn?: string[];
  outputArtifacts?: JobArtifactSpec[];
  timeoutMs?: number;
}

export interface JobSpec {
  id: string;
  name: string;
  scope?: ExecutionScope;
  inputArtifacts?: string[];
  steps: JobStepSpec[];
}

export type StepRunStatus =
  | "pending"
  | "running"
  | "succeeded"
  | "failed"
  | "cancelled"
  | "skipped";

export interface StepRunRecord {
  stepId: string;
  status: StepRunStatus;
  exitCode?: number;
  startedAt?: number;
  finishedAt?: number;
  producedArtifacts: string[];
  error?: string;
}

export interface PipelineRun {
  runId: string;
  specId: string;
  scope: ExecutionScope;
  status: StepRunStatus;
  steps: StepRunRecord[];
  inputArtifacts: string[];
  outputArtifacts: string[];
  startedAt: number;
  finishedAt?: number;
}

export interface CheckSpec {
  id: string;
  name: string;
  scope?: ExecutionScope;
  exe: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  failedOnlyArgs?: string[];
  timeoutMs?: number;
}

export type TestCaseStatus = "passed" | "failed" | "skipped";

export interface TestCaseResult {
  id: string;
  name: string;
  suite?: string;
  status: TestCaseStatus;
  durationMs: number;
  filePath?: string;
  line?: number;
  col?: number;
  message?: string;
  stackTrace?: string;
}

export interface TestReport {
  runId: string;
  checkId: string;
  scope: ExecutionScope;
  passed: number;
  failed: number;
  skipped: number;
  durationMs: number;
  cases: TestCaseResult[];
  artifacts: string[];
  createdAt: number;
}

// --- Sessions: PTY + Query Sessions (session.rs) ---

export interface PtyCreateReq {
  scope?: ExecutionScope;
  title?: string;
  shell?: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  cols?: number;
  rows?: number;
  rawPty?: boolean;
}

export interface PtySessionInfo {
  sessionId: string;
  scope: ExecutionScope;
  title: string;
  shell: string;
  cwd?: string;
  cols: number;
  rows: number;
  pid?: number;
  running: boolean;
  rawPty: boolean;
  createdAt: number;
}

export interface PtyGridSnapshot {
  sessionId: string;
  seq: number;
  cols: number;
  rows: number;
  cursorX: number;
  cursorY: number;
  altScreen: boolean;
  lines: string[];
  scrollbackLines: string[];
}

export interface PtyCommandBlock {
  id: string;
  sessionId: string;
  command: string;
  exitCode?: number;
  cwd?: string;
  startedAt: number;
  finishedAt?: number;
  cleanOutput: string;
}

export type QuerySessionMode = "readOnly" | "readWrite";
export type TxState = "idle" | "active" | "aborted";
export type TxOp = "begin" | "commit" | "rollback";
export type ExportFormat = "csv" | "json" | "parquet" | "markdown";

export interface QuerySessionInfo {
  sessionId: string;
  connectionId: string;
  driver: string;
  envTier: EnvTier;
  mode: QuerySessionMode;
  txState: TxState;
  unlockExpiresAt?: number;
  createdAt: number;
}

export interface SchemaNode {
  id: string;
  name: string;
  kind: string;
  parentId?: string;
  hasChildren: boolean;
  metadata?: JsonValue;
}

export interface QueryExecOpts {
  maxRows?: number;
  timeoutMs?: number;
  readOnlyGuard?: boolean;
}

export interface QueryExecReq {
  sessionId: string;
  statement: string;
  params?: JsonValue[];
  opts?: QueryExecOpts;
  approvalId?: string;
}

export interface DataTableColumn {
  name: string;
  dataType: string;
  nullable: boolean;
}

export interface DataTablePage {
  columns: DataTableColumn[];
  rows: JsonValue[][];
  nextCursor?: string;
  totalHint?: number;
  truncated: boolean;
}

export interface QueryExecHandle {
  executionId: string;
  sessionId: string;
  affectedRows?: number;
  durationMs: number;
  initialPage?: DataTablePage;
  approvalId?: string;
}

// --- Security, Approvals, Network, Toolchains (security.rs) ---

export type RiskLevel = "read" | "mutate" | "destructive";

export type Capability =
  | "fsRead"
  | "fsWriteScoped"
  | "execRegistered"
  | "execArbitrary"
  | "serviceRegister"
  | "queryDriver"
  | "netLocal"
  | "netExternal"
  | "secretUse"
  | "mcpExpose";

export type ApprovalDecision = "pending" | "approved" | "denied" | "expired";

export interface ApprovalRequest {
  approvalId: string;
  callerClientKind: ClientKind;
  scope: ExecutionScope;
  action: string;
  target: string;
  envTier: EnvTier;
  risk: RiskLevel;
  intentDigest: string;
  summary: string;
  previewCommand?: string;
  decision: ApprovalDecision;
  createdAt: number;
  expiresAt: number;
  decidedAt?: number;
  decidedBy?: ClientKind;
}

export type ProxyMode = "system" | "manual" | "direct";

export interface NetworkPolicy {
  proxyMode: ProxyMode;
  httpProxy?: string;
  httpsProxy?: string;
  socks5Proxy?: string;
  noProxy: string[];
  mirrors: Record<string, string>;
}

export interface ToolchainStatus {
  tool: string;
  available: boolean;
  path?: string;
  version?: string;
  portablePath?: string;
  installRemediation?: RemediationPlan;
}

// --- Telemetry, Diagnostics, Remediation, Events (telemetry.rs) ---

export type DiagnosticSeverity = "error" | "warning" | "info";
export type RemediationTier = "r1" | "r2" | "r3";

export type RemediationAction =
  | { kind: "execCommand"; exe: string; args: string[]; cwd?: string }
  | { kind: "killPortOwner"; port: number }
  | { kind: "startService"; serviceId: string }
  | { kind: "restartService"; serviceId: string }
  | { kind: "openInIde"; filePath: string; line?: number; col?: number }
  | { kind: "moduleInvoke"; moduleId: string; action: string; input?: JsonValue }
  | { kind: "manualGuide"; instructions: string };

export type RemediationVerifyAction =
  | { kind: "none" }
  | { kind: "probeService"; serviceId: string }
  | { kind: "rerunCheck"; checkId: string; failedOnly?: boolean }
  | { kind: "runCommand"; exe: string; args: string[]; cwd?: string }
  | { kind: "checkPortFree"; port: number };

export interface RemediationPlan {
  id: string;
  tier: RemediationTier;
  risk: RiskLevel;
  title: string;
  description: string;
  previewCommand?: string;
  affectedResources: string[];
  action: RemediationAction;
  verifyAction?: RemediationVerifyAction;
}

export interface RemediationOutcome {
  remediationId: string;
  diagnosticId?: string;
  applied: boolean;
  verified: boolean;
  resolved: boolean;
  output: string;
}

export interface DiagnosticItem {
  id: string;
  fingerprint: string;
  severity: DiagnosticSeverity;
  source: string;
  scope: ExecutionScope;
  filePath?: string;
  line?: number;
  col?: number;
  summary: string;
  cleanSnippet: string;
  count: number;
  firstSeen: number;
  lastSeen: number;
  resolved: boolean;
  remediations: RemediationPlan[];
}

export type LogLevel = "trace" | "debug" | "info" | "warn" | "error";

export interface LogEntry {
  seq: number;
  timestampMs: number;
  scope: ExecutionScope;
  source: string;
  level: LogLevel;
  message: string;
}

export interface AuditRecord {
  opId: string;
  timestampMs: number;
  actor: string;
  clientKind: ClientKind;
  scope: ExecutionScope;
  action: string;
  target: string;
  envTier: EnvTier;
  risk: RiskLevel;
  status: string;
  durationMs: number;
  affectedRows?: number;
  details?: string;
}

export type KernelEvent =
  | { kind: "serviceStateChanged"; status: ServiceRuntimeStatus }
  | { kind: "pipelineUpdated"; run: PipelineRun }
  | { kind: "checkCompleted"; report: TestReport }
  | { kind: "logAppended"; entry: LogEntry }
  | { kind: "diagnosticUpserted"; diagnostic: DiagnosticItem }
  | { kind: "diagnosticResolved"; diagnosticId: string }
  | { kind: "ptyOutput"; sessionId: string; dataBase64: string }
  | { kind: "ptyCommandFinished"; block: PtyCommandBlock }
  | { kind: "ptyExited"; sessionId: string; exitCode?: number }
  | { kind: "approvalCreated"; request: ApprovalRequest }
  | { kind: "approvalDecided"; approvalId: string; decision: ApprovalDecision }
  | { kind: "workspaceChanged"; workspaceId: string; changedPaths: string[] }
  | { kind: "moduleStateChanged"; moduleId: string; enabled: boolean }
  | { kind: "daemonShuttingDown" };

export interface EventEnvelope {
  seq: number;
  timestampMs: number;
  scope: ExecutionScope;
  payload: KernelEvent;
}

// --- Universal Render IR v1 (10 primitives, render_ir.rs) ---

export interface MarkdownHeading {
  level: number;
  title: string;
  anchor: string;
}

export type ChartType = "line" | "bar" | "scatter" | "area" | "distribution";

export interface ChartSeries {
  name: string;
  points: [JsonValue, number][];
}

export type DiffMode = "split" | "unified" | "structured";

export interface DiffHunk {
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  lines: string[];
}

export interface StructuredDiffEntry {
  path: string;
  change: string;
  before?: JsonValue;
  after?: JsonValue;
}

export interface TopologyNode {
  id: string;
  label: string;
  kind: string;
  status: string;
}

export interface TopologyEdge {
  from: string;
  to: string;
  label?: string;
  status: string;
}

export type RenderIr =
  | {
      kind: "codeText";
      content: string;
      language?: string;
      filePath?: string;
      startLine: number;
      totalLines: number;
      truncated: boolean;
    }
  | {
      kind: "markdown";
      content: string;
      title?: string;
      toc: MarkdownHeading[];
    }
  | {
      kind: "dataTable";
      title?: string;
      page: DataTablePage;
      sortable: boolean;
      filterable: boolean;
    }
  | {
      kind: "chartSpec";
      title: string;
      chartType: ChartType;
      xLabel?: string;
      yLabel?: string;
      series: ChartSeries[];
    }
  | {
      kind: "treeJson";
      title?: string;
      root: JsonValue;
    }
  | {
      kind: "diffView";
      title?: string;
      mode: DiffMode;
      leftLabel: string;
      rightLabel: string;
      hunks: DiffHunk[];
      structuredChanges: StructuredDiffEntry[];
    }
  | {
      kind: "safeHtml";
      title?: string;
      previewUrl: string;
      mime: string;
      sandboxFlags: string[];
    }
  | {
      kind: "testReport";
      report: TestReport;
    }
  | {
      kind: "topologyGraph";
      title?: string;
      nodes: TopologyNode[];
      edges: TopologyEdge[];
    }
  | {
      kind: "artifactList";
      title?: string;
      artifacts: ArtifactRecord[];
    };

// --- Modules & Dynamic MCP (manifest.rs, mcp.rs) ---

export type ModuleRuntimeTier = "l1Declarative" | "l2QuickJs" | "l3Sidecar";

export interface DetectionMatch {
  moduleId: string;
  detectorId: string;
  confidence: number;
  evidence: string[];
}

export interface TaskContribution {
  id: string;
  name: string;
  description: string;
  risk: RiskLevel;
  inputSchema?: JsonValue;
  handler?: string;
}

export interface QueryDriverContribution {
  driverId: string;
  displayName: string;
  supportsTransactions: boolean;
  supportsExplain: boolean;
  authSchema: Record<string, JsonValue>;
}

export interface McpToolContribution {
  name: string;
  description: string;
  risk: RiskLevel;
  inputSchema?: JsonValue;
  handler: string;
  maxOutputBytes?: number;
}

export interface ModuleContributions {
  detectors: Array<{ id: string; name: string; filePatterns: string[]; confidence: number }>;
  services: Array<{ id: string; name: string; exe: string; args: string[]; ports: number[] }>;
  tasks: TaskContribution[];
  checks: Array<{ id: string; name: string; description: string }>;
  queryDrivers: QueryDriverContribution[];
  previewers: Array<{ id: string; mimeTypes: string[]; extensions: string[]; handler: string }>;
  differs: Array<{ id: string; mimeTypes: string[]; extensions: string[]; handler: string }>;
  diagnostics: Array<{ id: string; name: string; severity: DiagnosticSeverity }>;
  remediators: Array<{ id: string; title: string; tier: RemediationTier; risk: RiskLevel }>;
  mcpTools: McpToolContribution[];
}

export interface ModuleManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  runtime: ModuleRuntimeTier;
  capabilities: Capability[];
  contributions: ModuleContributions;
}

export interface ModuleInfo {
  manifest: ModuleManifest;
  enabled: boolean;
  rootDir: string;
  runningSidecar: boolean;
  lastError?: string;
}

export interface DynamicMcpTool {
  name: string;
  moduleId: string;
  description: string;
  risk: RiskLevel;
  inputSchema: JsonValue;
  maxOutputBytes: number;
}

// --- High-level RPC Response Payloads ---

export interface DaemonStatusResp {
  version: string;
  pid: number;
  os: string;
  arch: string;
  kovaHome: string;
  startedAt: number;
  uptimeMs: number;
  eventSeq: number;
  previewBridgeAddr: string;
  vaultBackend: string;
  workspaces: number;
  services: number;
  ptys: number;
  modules: number;
}

export interface WorkspaceOverviewResp {
  workspaces: WorkspaceRecord[];
  services: ServiceRuntimeStatus[];
  connections: ConnectionRecord[];
  openDiagnostics: DiagnosticItem[];
  recentChecks: TestReport[];
  activePtys: PtySessionInfo[];
  modules: Array<{
    id: string;
    runtime: ModuleRuntimeTier;
    enabled: boolean;
    runningSidecar: boolean;
  }>;
}

export interface DoctorRunResp {
  os: string;
  arch: string;
  vaultBackend: string;
  networkPolicy: NetworkPolicy;
  toolchains: ToolchainStatus[];
  services: ServiceRuntimeStatus[];
  openDiagnostics: number;
}

export interface ConnectionTestResp {
  connection: ConnectionRecord;
  healthy: boolean;
  details: Record<string, JsonValue>;
}

export interface ParsedConnectionUri {
  driver: string;
  config: Record<string, JsonValue>;
  hasPassword: boolean;
  suggestedSecretKey?: string;
  warnings: string[];
}

export interface LocalDbCandidate {
  id?: string;
  name: string;
  driver: string;
  source?: string;
  discoveredFrom?: string;
  config: Record<string, JsonValue>;
  envTier?: EnvTier;
  notes?: string;
}

export interface GitChangedFile {
  path: string;
  code: string;
  origPath?: string;
}

export interface GitStatusResp {
  headOid: string | null;
  branch: string | null;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  staged: GitChangedFile[];
  unstaged: GitChangedFile[];
  untracked: string[];
  conflicts: GitChangedFile[];
  clean: boolean;
}

export interface GitTopologyResp {
  status: GitStatusResp | null;
  branches: Array<{ name: string; targetShort: string; current: boolean }>;
  worktrees: Array<{
    path: string;
    head: string | null;
    branch: string | null;
    detached: boolean;
    bare: boolean;
    locked: boolean;
    prunable: boolean;
  }>;
  commits: Array<{
    hash: string;
    shortHash: string;
    parents: string[];
    refs: string[];
    author: string;
    timestamp: number;
    subject: string;
  }>;
  topology: Extract<RenderIr, { kind: "topologyGraph" }>;
}

export interface GitDiffResp {
  delegated: boolean;
  stats: {
    files: Array<{ path: string; added: number; deleted: number; binary: boolean }>;
    totalAdded: number;
    totalDeleted: number;
  };
  diffView: Extract<RenderIr, { kind: "diffView" }>;
}

export interface ConnectionStateInfo {
  connected: boolean;
  kovaHome: string;
  endpoint: string;
  daemonPid?: number;
  daemonVersion?: string;
  sessionId?: string;
  lastSeq: number;
}

export interface StreamStatePayload {
  status: "connected" | "reconnecting" | "disconnected" | "cursorExpired";
  lastSeq: number;
  startSeq?: number;
  cursorExpired?: boolean;
  daemonPid?: number;
  daemonVersion?: string;
  error?: string;
}

export interface PlatformInfo {
  os: string;
  arch: string;
  kovaVersion: string;
  protocolVersion: string;
}

export interface McpClientConfigResult {
  target: string;
  mcpBinary: string;
  cliCommand: string;
  configJson: string;
}

export interface DetectedIdeInfo {
  id: string;
  label: string;
  command: string;
  installed: boolean;
}
