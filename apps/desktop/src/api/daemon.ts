import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type {
  ApprovalRequest,
  ArtifactRecord,
  AuditRecord,
  CheckSpec,
  ConnectionRecord,
  ConnectionStateInfo,
  ConnectionTestResp,
  DaemonStatusResp,
  DataTablePage,
  DetectedIdeInfo,
  DetectionMatch,
  DiagnosticItem,
  DoctorRunResp,
  DynamicMcpTool,
  EnvTier,
  EventEnvelope,
  ExecutionScope,
  ExportFormat,
  JobSpec,
  JsonValue,
  LogEntry,
  McpClientConfigResult,
  ModuleInfo,
  PipelineRun,
  PlatformInfo,
  PtyCommandBlock,
  PtyCreateReq,
  PtyGridSnapshot,
  PtySessionInfo,
  QueryExecHandle,
  QueryExecReq,
  QuerySessionInfo,
  QuerySessionMode,
  RemediationOutcome,
  RemediationPlan,
  RenderIr,
  RpcCallError,
  SchemaNode,
  ServiceRuntimeStatus,
  ServiceSpec,
  StreamStatePayload,
  TestReport,
  TxOp,
  TxState,
  WorkspaceOverviewResp,
  WorkspaceRecord,
  WorktreeRecord,
} from "../types/protocol";

export class KovaRpcError extends Error {
  readonly kind: "rpc" | "ipc";
  readonly code: string;
  readonly data?: JsonValue;

  constructor(err: RpcCallError) {
    super(err.message);
    this.name = "KovaRpcError";
    this.kind = err.kind;
    this.code = err.code;
    this.data = err.data;
  }

  get approvalId(): string | undefined {
    if (
      this.data &&
      typeof this.data === "object" &&
      !Array.isArray(this.data) &&
      typeof this.data.approvalId === "string"
    ) {
      return this.data.approvalId;
    }
    return undefined;
  }

  get isApprovalRequired(): boolean {
    return this.code === "approvalRequired";
  }

  get isReadOnlyLocked(): boolean {
    return this.code === "readOnlyLocked";
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function normalizeError(err: unknown): KovaRpcError {
  if (err instanceof KovaRpcError) return err;
  if (err && typeof err === "object") {
    const rec = err as Record<string, unknown>;
    if (typeof rec.code === "string" && typeof rec.message === "string") {
      return new KovaRpcError({
        kind: rec.kind === "rpc" ? "rpc" : "ipc",
        code: rec.code,
        message: rec.message,
        data: rec.data as JsonValue | undefined,
      });
    }
  }
  return new KovaRpcError({
    kind: "ipc",
    code: "internal",
    message: err instanceof Error ? err.message : String(err),
  });
}

export async function rpcCall<T = JsonValue>(
  method: string,
  params: Record<string, unknown> = {},
): Promise<T> {
  if (!isTauriRuntime()) {
    throw new KovaRpcError({
      kind: "ipc",
      code: "disconnected",
      message: "Tauri native IPC runtime is not active (launch via Kova desktop shell).",
    });
  }
  try {
    return await invoke<T>("daemon_rpc", { method, params });
  } catch (err) {
    throw normalizeError(err);
  }
}

// --- Native Tauri Bridge Commands ---

export const nativeBridge = {
  connectionInfo: (): Promise<ConnectionStateInfo> => invoke("daemon_connection_info"),
  reconnect: (): Promise<ConnectionStateInfo> => invoke("daemon_reconnect"),
  subscribeFrom: (fromSeq: number): Promise<ConnectionStateInfo> =>
    invoke("daemon_subscribe_from", { fromSeq }),
  closeWindowKeepDaemon: (): Promise<void> => invoke("desktop_close_keep_daemon"),
  quitKovaAndDaemon: (): Promise<void> => invoke("daemon_quit_app"),
  openInIde: (
    filePath: string,
    line?: number,
    col?: number,
    preferredIde?: string,
  ): Promise<string> =>
    invoke("open_in_ide", {
      filePath,
      line: line ?? null,
      col: col ?? null,
      preferredIde: preferredIde ?? null,
    }),
  revealInFileManager: (path: string): Promise<void> =>
    invoke("reveal_in_file_manager", { path }),
  getMcpClientConfig: (target: string): Promise<McpClientConfigResult> =>
    invoke("get_mcp_client_config", { target }),
  getPlatformInfo: (): Promise<PlatformInfo> => invoke("get_platform_info"),
  getAppLocale: (): Promise<string> => invoke("get_app_locale"),
  setAppLocale: (locale: string): Promise<string> => invoke("set_app_locale", { locale }),
  setWindowCloseBehavior: (confirmOnClose: boolean): Promise<void> =>
    invoke("set_window_close_behavior", { confirmOnClose }),
  detectInstalledIdes: (): Promise<DetectedIdeInfo[]> => invoke("detect_installed_ides"),

  async pickDirectory(title = "Select Workspace Folder"): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    const selected = await openDialog({ directory: true, multiple: false, title });
    return typeof selected === "string" ? selected : null;
  },

  async pickFile(
    title = "Select File",
    filters?: Array<{ name: string; extensions: string[] }>,
  ): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    const selected = await openDialog({ directory: false, multiple: false, title, filters });
    return typeof selected === "string" ? selected : null;
  },

  listenEvents: (handler: (envelope: EventEnvelope) => void): Promise<UnlistenFn> =>
    listen<EventEnvelope>("kova://event", (ev) => handler(ev.payload)),

  listenStreamState: (handler: (state: StreamStatePayload) => void): Promise<UnlistenFn> =>
    listen<StreamStatePayload>("kova://stream-state", (ev) => handler(ev.payload)),

  listenQuitRequested: (handler: () => void): Promise<UnlistenFn> =>
    listen("kova://request-quit", () => handler()),

  listenCommandPalette: (handler: () => void): Promise<UnlistenFn> =>
    listen("kova://open-command-palette", () => handler()),

  listenOpenSettings: (handler: () => void): Promise<UnlistenFn> =>
    listen("kova://open-settings", () => handler()),

  listenSwitchTab: (handler: (tab: string) => void): Promise<UnlistenFn> =>
    listen<{ tab?: string }>("kova://switch-tab", (ev) => {
      if (ev.payload?.tab) handler(ev.payload.tab);
    }),

  listenToggleDrawer: (handler: () => void): Promise<UnlistenFn> =>
    listen("kova://toggle-drawer", () => handler()),
};

// --- Strongly-typed Kova v2 RPC API (100% aligned with crates/kova-protocol/src/lib.rs) ---

export const kovaApi = {
  // Daemon & Workspace / Worktree
  daemonStatus: () => rpcCall<DaemonStatusResp>("daemon.status"),
  daemonShutdown: () => rpcCall<{ shuttingDown: boolean }>("daemon.shutdown"),

  workspaceOpen: (path: string, tags: string[] = []) =>
    rpcCall<{ workspace: WorkspaceRecord; detections: DetectionMatch[] }>("workspace.open", {
      path,
      tags,
    }),
  workspaceList: () => rpcCall<{ workspaces: WorkspaceRecord[] }>("workspace.list"),
  workspaceRemove: (id: string) => rpcCall<{ removed: boolean }>("workspace.remove", { id }),
  workspaceOverview: (scope?: ExecutionScope) =>
    rpcCall<WorkspaceOverviewResp>("workspace.overview", scope ? { scope } : {}),

  worktreeAdd: (projectId: string, name: string, branch: string, path: string) =>
    rpcCall<WorktreeRecord>("worktree.add", { projectId, name, branch, path }),
  worktreeList: (projectId?: string) =>
    rpcCall<{ worktrees: WorktreeRecord[] }>(
      "worktree.list",
      projectId ? { projectId } : {},
    ),
  worktreeRemove: (id: string) => rpcCall<{ removed: boolean }>("worktree.remove", { id }),

  // Services / Jobs / Checks
  serviceRegister: (spec: ServiceSpec) =>
    rpcCall<ServiceRuntimeStatus>("service.register", spec as unknown as Record<string, unknown>),
  serviceList: () => rpcCall<{ services: ServiceRuntimeStatus[] }>("service.list"),
  serviceUp: (id?: string) =>
    rpcCall<{ services: ServiceRuntimeStatus[] }>("service.up", id ? { id } : {}),
  serviceDown: (id?: string) =>
    rpcCall<{ services: ServiceRuntimeStatus[] }>("service.down", id ? { id } : {}),
  serviceLogs: (id: string, limit = 200, stripAnsi = true) =>
    rpcCall<{ logs: LogEntry[] }>("service.logs", { id, limit, stripAnsi }),

  jobRun: (spec: JobSpec) =>
    rpcCall<PipelineRun>("job.run", spec as unknown as Record<string, unknown>),
  jobStatus: (runId: string) => rpcCall<PipelineRun>("job.status", { runId }),
  jobCancel: (runId: string) => rpcCall<{ cancelled: boolean }>("job.cancel", { runId }),
  jobRetryStep: (runId: string, stepId: string) =>
    rpcCall<PipelineRun>("job.retryStep", { runId, stepId }),

  checkRegister: (spec: CheckSpec) =>
    rpcCall<CheckSpec>("check.register", spec as unknown as Record<string, unknown>),
  checkList: () => rpcCall<{ checks: CheckSpec[]; reports: TestReport[] }>("check.list"),
  checkRun: (id?: string, failedOnly = false) =>
    rpcCall<{ reports: TestReport[] }>("check.run", { ...(id ? { id } : {}), failedOnly }),

  // PTY Terminal (OMZ / p10k)
  ptyCreate: (req: PtyCreateReq) =>
    rpcCall<PtySessionInfo>("pty.create", req as unknown as Record<string, unknown>),
  ptyList: () => rpcCall<{ sessions: PtySessionInfo[] }>("pty.list"),
  ptyWrite: (sessionId: string, data: string) =>
    rpcCall<{ ok: boolean }>("pty.write", { sessionId, data }),
  ptyResize: (sessionId: string, cols: number, rows: number) =>
    rpcCall<PtySessionInfo>("pty.resize", { sessionId, cols, rows }),
  ptySnapshot: (sessionId: string) =>
    rpcCall<PtyGridSnapshot>("pty.snapshot", { sessionId }),
  ptyBlocks: (sessionId: string, limit = 30) =>
    rpcCall<{ blocks: PtyCommandBlock[] }>("pty.blocks", { sessionId, limit }),
  ptyClose: (sessionId: string) =>
    rpcCall<{ closed: boolean }>("pty.close", { sessionId }),

  // Connections & Query Session (DBeaver-lite)
  connectionList: () => rpcCall<{ connections: ConnectionRecord[] }>("connection.list"),
  connectionAdd: (params: {
    id?: string;
    name: string;
    driver: string;
    envTier: EnvTier;
    config: Record<string, JsonValue>;
    secretRefs?: string[];
    tags?: string[];
    discoveredFrom?: string;
    allowProdDestructive?: boolean;
    mcpAuthorizedProdRead?: boolean;
  }) => rpcCall<ConnectionRecord>("connection.add", params),
  connectionTest: (id: string) => rpcCall<ConnectionTestResp>("connection.test", { id }),
  connectionRemove: (id: string) => rpcCall<{ removed: boolean }>("connection.remove", { id }),

  querySessionOpen: (connectionId: string, mode: QuerySessionMode = "readOnly") =>
    rpcCall<QuerySessionInfo>("query.session.open", { connectionId, mode }),
  querySessionUnlock: (sessionId: string, ttlSecs = 300) =>
    rpcCall<QuerySessionInfo>("query.session.unlock", { sessionId, ttlSecs }),
  querySessionClose: (sessionId: string) =>
    rpcCall<{ closed: boolean }>("query.session.close", { sessionId }),
  querySchemaTree: (sessionId: string, parentNode?: string) =>
    rpcCall<{ nodes: SchemaNode[] }>(
      "query.schema.tree",
      parentNode ? { sessionId, parentNode } : { sessionId },
    ),
  queryExecute: (req: QueryExecReq) =>
    rpcCall<QueryExecHandle>("query.execute", req as unknown as Record<string, unknown>),
  queryExplain: (sessionId: string, statement: string) =>
    rpcCall<RenderIr>("query.explain", { sessionId, statement }),
  queryFetchPage: (executionId: string, cursor?: string, pageSize = 200) =>
    rpcCall<DataTablePage>("query.fetch_page", {
      executionId,
      ...(cursor ? { cursor } : {}),
      pageSize,
    }),
  queryCancel: (executionId: string) =>
    rpcCall<{ cancelled: boolean }>("query.cancel", { executionId }),
  queryTx: (sessionId: string, op: TxOp) =>
    rpcCall<{ txState: TxState }>("query.tx", { sessionId, op }),
  queryExportArtifact: (executionId: string, format: ExportFormat, targetPath?: string) =>
    rpcCall<ArtifactRecord>("query.export_artifact", {
      executionId,
      format,
      ...(targetPath ? { targetPath } : {}),
    }),

  // Artifacts & Read-Only Bridge
  artifactList: (limit = 100) => rpcCall<{ artifacts: ArtifactRecord[] }>("artifact.list", { limit }),
  artifactGet: (id: string) => rpcCall<ArtifactRecord>("artifact.get", { id }),
  artifactPreviewUrl: (id: string) =>
    rpcCall<{ previewUrl: string }>("artifact.previewUrl", { id }),

  // Diagnostics / Remediation / Doctor
  diagnosticList: (scope?: ExecutionScope, includeResolved = false) =>
    rpcCall<{ diagnostics: DiagnosticItem[] }>("diagnostic.list", {
      ...(scope ? { scope } : {}),
      includeResolved,
    }),
  diagnosticResolve: (id: string) =>
    rpcCall<{ resolved: boolean }>("diagnostic.resolve", { id }),
  remediationList: () =>
    rpcCall<{ remediations: Array<{ diagnosticId: string; plan: RemediationPlan }> }>(
      "remediation.list",
    ),
  remediationApply: (remediationId: string, approvalId?: string) =>
    rpcCall<RemediationOutcome>("remediation.apply", {
      remediationId,
      ...(approvalId ? { approvalId } : {}),
    }),
  doctorRun: (tools?: string[]) =>
    rpcCall<DoctorRunResp>("doctor.run", tools && tools.length ? { tools } : {}),

  // Security / Approvals / Audit
  secretSet: (key: string, value: string) =>
    rpcCall<{ key: string; stored: boolean }>("secret.set", { key, value }),
  secretList: () => rpcCall<{ keys: string[] }>("secret.list"),
  secretDelete: (key: string) =>
    rpcCall<{ key: string; deleted: boolean }>("secret.delete", { key }),

  approvalList: (pendingOnly = true) =>
    rpcCall<{ approvals: ApprovalRequest[] }>("approval.list", { pendingOnly }),
  approvalDecide: (approvalId: string, approve: boolean) =>
    rpcCall<ApprovalRequest>("approval.decide", { approvalId, approve }),

  auditList: (limit = 100) => rpcCall<{ records: AuditRecord[] }>("audit.list", { limit }),

  // Modules & Dynamic MCP
  moduleList: () => rpcCall<{ modules: ModuleInfo[] }>("module.list"),
  moduleInspect: (id: string) => rpcCall<ModuleInfo>("module.inspect", { id }),
  moduleEnable: (id: string) => rpcCall<ModuleInfo>("module.enable", { id }),
  moduleDisable: (id: string) => rpcCall<ModuleInfo>("module.disable", { id }),
  moduleDetect: (path: string) =>
    rpcCall<{ detections: DetectionMatch[] }>("module.detect", { path }),
  moduleRunTask: <T = JsonValue>(params: {
    moduleId: string;
    taskId: string;
    scope?: ExecutionScope;
    envTier?: EnvTier;
    input?: Record<string, unknown>;
    approvalId?: string;
  }) => rpcCall<T>("module.runTask", params),
  modulePreview: (path: string, scope?: ExecutionScope, mime?: string) =>
    rpcCall<RenderIr>("module.preview", {
      path,
      ...(scope ? { scope } : {}),
      ...(mime ? { mime } : {}),
    }),
  moduleDiff: (params: {
    left: JsonValue;
    right: JsonValue;
    scope?: ExecutionScope;
    mime?: string;
    ext?: string;
  }) => rpcCall<RenderIr>("module.diff", params),

  mcpToolsList: () => rpcCall<{ tools: DynamicMcpTool[] }>("mcp.tools.list"),
  mcpToolsCall: (name: string, argumentsObj: Record<string, unknown> = {}, scope?: ExecutionScope) =>
    rpcCall<{ content: string; truncated: boolean; maxBytes: number }>("mcp.tools.call", {
      name,
      arguments: argumentsObj,
      ...(scope ? { scope } : {}),
    }),
};
