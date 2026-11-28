import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import type {
  ActionResult,
  ConvertRequest,
  ConvertResponse,
  DiagnosticItem,
  DiagnosticSeverity,
  DiagnosticsSummary,
  DiffResponse,
  ExecutionScope,
  FileEntry,
  FileFilter,
  FlashLeaseRequest,
  FlashLeaseResult,
  HardwareToolchainInfo,
  KernelEvent,
  KernelInfo,
  LoadedModule,
  McpClientConfig,
  McpStatusResponse,
  OfficialCatalogEntry,
  PortOwnerInfo,
  PreviewOptions,
  PreviewResponse,
  ProjectRecord,
  ProjectTemplate,
  PtyCreateRequest,
  PtySessionInfo,
  PtySnapshot,
  SerialLogChunk,
  SerialOpenConfig,
  SerialPortInfo,
  ServiceDefinition,
  ServiceInfo,
  ServiceLogEntry,
  ShellInfo,
  TaskRunRecord,
  ToolchainInfo,
  TranspileRequest,
  TranspileResponse,
  WorkspaceContext,
} from "../types/kova";

export function parseError(err: unknown): string {
  if (typeof err === "string") {
    try {
      const parsed = JSON.parse(err) as { message?: string };
      if (parsed.message) return parsed.message;
    } catch {
      // plain text
    }
    return err;
  }
  if (err instanceof Error) return err.message;
  return String(err);
}

export async function pickDirectory(title: string, defaultPath?: string): Promise<string | null> {
  const selected = await openDialog({
    directory: true,
    multiple: false,
    title,
    defaultPath,
  });
  return typeof selected === "string" && selected.length > 0 ? selected : null;
}

export async function pickFile(
  title: string,
  filters?: FileFilter[],
  defaultPath?: string
): Promise<string | null> {
  const selected = await openDialog({
    directory: false,
    multiple: false,
    title,
    defaultPath,
    filters: filters && filters.length > 0 ? filters : undefined,
  });
  return typeof selected === "string" && selected.length > 0 ? selected : null;
}

export async function pickFiles(
  title: string,
  filters?: FileFilter[],
  defaultPath?: string
): Promise<string[]> {
  const selected = (await openDialog({
    directory: false,
    multiple: true,
    title,
    defaultPath,
    filters: filters && filters.length > 0 ? filters : undefined,
  })) as string | string[] | null;
  if (Array.isArray(selected)) {
    return selected.filter((p): p is string => typeof p === "string" && p.length > 0);
  }
  if (typeof selected === "string" && selected.length > 0) {
    return [selected];
  }
  return [];
}

export function subscribeKernelEvents(handler: (ev: KernelEvent) => void): Promise<UnlistenFn> {
  return listen<KernelEvent>("kova://event", (event) => {
    handler(event.payload);
  });
}

export function getKernelInfo(): Promise<KernelInfo> {
  return invoke("get_kernel_info");
}

export function getSetting<T = unknown>(key: string): Promise<T | null> {
  return invoke("get_setting", { key });
}

export function setSetting(key: string, value: unknown): Promise<void> {
  return invoke("set_setting", { key, value });
}

export function listTemplates(): Promise<ProjectTemplate[]> {
  return invoke("list_templates");
}

export function listRecentProjects(): Promise<ProjectRecord[]> {
  return invoke("list_recent_projects");
}

export function removeRecentProject(projectId: string): Promise<boolean> {
  return invoke("remove_recent_project", { projectId });
}

export function createProject(request: {
  parentDir: string;
  name: string;
  templateId: string;
  gitInit: boolean;
  defaultBranch: string;
  initialCommit: boolean;
  remoteUrl?: string;
  externalSourceKind?: "local" | "git";
  externalSource?: string;
  externalBranch?: string;
}): Promise<WorkspaceContext> {
  return invoke("create_project", { request });
}

export function openProject(path: string): Promise<WorkspaceContext> {
  return invoke("open_project", { path });
}

export function openProjectById(projectId: string): Promise<WorkspaceContext> {
  return invoke("open_project_by_id", { projectId });
}

export function cloneProject(request: {
  url: string;
  parentDir: string;
  folderName?: string;
  branch?: string;
  depth?: number;
}): Promise<WorkspaceContext> {
  return invoke("clone_project", { request });
}

export function refreshWorkspace(projectId: string): Promise<WorkspaceContext> {
  return invoke("refresh_workspace", { projectId });
}

export function listProjectDir(
  projectId: string,
  relPath: string,
  includeHidden = false
): Promise<FileEntry[]> {
  return invoke("list_project_dir", { projectId, relPath, includeHidden });
}

export function listModules(projectId?: string): Promise<LoadedModule[]> {
  return invoke("list_modules", { projectId: projectId ?? null });
}

export function listToolboxModules(): Promise<LoadedModule[]> {
  return invoke("list_toolbox_modules");
}

export function reloadModules(): Promise<LoadedModule[]> {
  return invoke("reload_modules");
}

export function setModuleEnabled(moduleId: string, enabled: boolean): Promise<LoadedModule[]> {
  return invoke("set_module_enabled", { moduleId, enabled });
}

export function setProjectModuleOverride(
  projectId: string,
  moduleId: string,
  enabled: boolean | null
): Promise<WorkspaceContext> {
  return invoke("set_project_module_override", { projectId, moduleId, enabled });
}

export function deleteModule(moduleId: string): Promise<LoadedModule[]> {
  return invoke("delete_module", { moduleId });
}

export function listOfficialCatalog(): Promise<OfficialCatalogEntry[]> {
  return invoke("list_official_catalog");
}

export function installOfficialModule(moduleId: string): Promise<LoadedModule[]> {
  return invoke("install_official_module", { moduleId });
}

export function addModuleDir(dirPath: string): Promise<LoadedModule[]> {
  return invoke("add_module_dir", { dirPath });
}

export function removeModuleDir(dirPath: string): Promise<LoadedModule[]> {
  return invoke("remove_module_dir", { dirPath });
}

export function createSampleModule(): Promise<string> {
  return invoke("create_sample_module");
}

export function queryModule<T = unknown>(
  projectId: string,
  moduleId: string,
  queryName: string,
  params?: Record<string, unknown>
): Promise<T> {
  return invoke("query_module", {
    projectId,
    moduleId,
    queryName,
    params: params ?? {},
  });
}

export function queryModuleScoped<T = unknown>(
  scope: ExecutionScope,
  moduleId: string,
  queryName: string,
  params?: Record<string, unknown>
): Promise<T> {
  return invoke("query_module_scoped", {
    scope,
    moduleId,
    queryName,
    params: params ?? {},
  });
}

export function invokeModuleAction(
  projectId: string,
  moduleId: string,
  actionId: string,
  inputs?: Record<string, unknown>
): Promise<ActionResult> {
  return invoke("invoke_module_action", {
    projectId,
    moduleId,
    actionId,
    inputs: inputs ?? {},
  });
}

export function invokeModuleActionScoped(
  scope: ExecutionScope,
  moduleId: string,
  actionId: string,
  inputs?: Record<string, unknown>
): Promise<ActionResult> {
  return invoke("invoke_module_action_scoped", {
    scope,
    moduleId,
    actionId,
    inputs: inputs ?? {},
  });
}

export function listTaskRuns(projectId?: string, limit = 60): Promise<TaskRunRecord[]> {
  return invoke("list_task_runs", { projectId: projectId ?? null, limit });
}

export function cancelTask(runId: string): Promise<boolean> {
  return invoke("cancel_task", { runId });
}

export function openInFileManager(path: string): Promise<void> {
  return invoke("open_in_file_manager", { path });
}

export function openInExternalApp(path: string, line?: number): Promise<void> {
  return invoke("open_in_external_app", { path, line: line ?? null });
}

export function openInExternalTerminal(path: string): Promise<void> {
  return invoke("open_in_external_terminal", { path });
}

export function openInFinder(path: string): Promise<void> {
  return openInFileManager(path);
}

export function openInTerminal(path: string): Promise<void> {
  return openInExternalTerminal(path);
}

// ---- M2: Universal Read-Only Preview, Diff & Conversion ----

export function previewFile(
  scope: ExecutionScope,
  filePath: string,
  options?: PreviewOptions
): Promise<PreviewResponse> {
  return invoke("preview_file", {
    scope,
    filePath,
    options: options ?? {},
  });
}

export function diffFiles(leftPath: string, rightPath: string): Promise<DiffResponse> {
  return invoke("diff_files", { leftPath, rightPath });
}

export function diffGitFile(
  projectId: string,
  relPath: string,
  baseRev: string,
  targetRev: string
): Promise<DiffResponse> {
  return invoke("diff_git_file", { projectId, relPath, baseRev, targetRev });
}

export function detectConvertToolchains(): Promise<ToolchainInfo[]> {
  return invoke("detect_convert_toolchains");
}

export function convertDocument(request: ConvertRequest): Promise<ConvertResponse> {
  return invoke("convert_document", { request });
}

export function transpileStructured(request: TranspileRequest): Promise<TranspileResponse> {
  return invoke("transpile_structured", { request });
}

// ---- M3: Modern Cross-Platform PTY Terminal ----

export function listAvailableShells(): Promise<ShellInfo[]> {
  return invoke("list_available_shells");
}

export function ptyCreate(request: PtyCreateRequest = {}): Promise<PtySessionInfo> {
  return invoke("pty_create", { request });
}

export function ptyWrite(sessionId: string, data: string): Promise<void> {
  return invoke("pty_write", { sessionId, data });
}

export function ptyResize(sessionId: string, cols: number, rows: number): Promise<void> {
  return invoke("pty_resize", { sessionId, cols, rows });
}

export function ptyClose(sessionId: string): Promise<boolean> {
  return invoke("pty_close", { sessionId });
}

export function ptyList(): Promise<PtySessionInfo[]> {
  return invoke("pty_list");
}

export function ptySnapshot(sessionId: string): Promise<PtySnapshot> {
  return invoke("pty_snapshot", { sessionId });
}

export function ptyReadCleanTail(sessionId: string, tailLines = 200): Promise<string> {
  return invoke("pty_read_clean_tail", { sessionId, tailLines });
}

// ---- M3: Project Services & Port Guard ----

export function serviceDiscover(projectId: string): Promise<ServiceDefinition[]> {
  return invoke("service_discover", { projectId });
}

export function serviceList(projectId: string): Promise<ServiceInfo[]> {
  return invoke("service_list", { projectId });
}

export function serviceStart(projectId: string, serviceId: string): Promise<ServiceInfo> {
  return invoke("service_start", { projectId, serviceId });
}

export function serviceStop(projectId: string, serviceId: string): Promise<ServiceInfo> {
  return invoke("service_stop", { projectId, serviceId });
}

export function serviceRestart(projectId: string, serviceId: string): Promise<ServiceInfo> {
  return invoke("service_restart", { projectId, serviceId });
}

export function serviceStartAll(projectId: string): Promise<ServiceInfo[]> {
  return invoke("service_start_all", { projectId });
}

export function serviceStopAll(projectId: string): Promise<ServiceInfo[]> {
  return invoke("service_stop_all", { projectId });
}

export function serviceLogs(
  projectId: string,
  serviceId: string,
  tailLines = 400
): Promise<ServiceLogEntry[]> {
  return invoke("service_logs", { projectId, serviceId, tailLines });
}

export function inspectPort(port: number): Promise<PortOwnerInfo[]> {
  return invoke("inspect_port", { port });
}

export function killPortOwner(pid: number): Promise<boolean> {
  return invoke("kill_port_owner", { pid });
}

// ---- M3: Real-Time Diagnostics ----

export function listDiagnostics(params?: {
  projectId?: string | null;
  source?: string | null;
  severity?: DiagnosticSeverity | null;
  limit?: number;
}): Promise<DiagnosticItem[]> {
  return invoke("list_diagnostics", {
    projectId: params?.projectId ?? null,
    source: params?.source ?? null,
    severity: params?.severity ?? null,
    limit: params?.limit ?? 200,
  });
}

export function diagnosticsSummary(projectId?: string | null): Promise<DiagnosticsSummary> {
  return invoke("diagnostics_summary", { projectId: projectId ?? null });
}

export function clearDiagnostics(projectId?: string | null): Promise<void> {
  return invoke("clear_diagnostics", { projectId: projectId ?? null });
}

// ---- M3: OS-Aware Hardware & Native Serial ----

export function listSerialPorts(): Promise<SerialPortInfo[]> {
  return invoke("list_serial_ports");
}

export function detectHardwareToolchains(): Promise<HardwareToolchainInfo[]> {
  return invoke("detect_hardware_toolchains");
}

export function serialOpen(config: SerialOpenConfig): Promise<SerialOpenConfig> {
  return invoke("serial_open", { config });
}

export function serialClose(portName: string): Promise<boolean> {
  return invoke("serial_close", { portName });
}

export function serialWrite(portName: string, data: string, hexMode = false): Promise<number> {
  return invoke("serial_write", { portName, data, hexMode });
}

export function serialReadTail(portName: string, maxChunks = 400): Promise<SerialLogChunk[]> {
  return invoke("serial_read_tail", { portName, maxChunks });
}

export function serialListOpen(): Promise<SerialOpenConfig[]> {
  return invoke("serial_list_open");
}

export function flashWithLease(request: FlashLeaseRequest): Promise<FlashLeaseResult> {
  return invoke("flash_with_lease", { request });
}

// ---- M4: Local Shared Host IPC & MCP Integration ----

export function getMcpStatus(): Promise<McpStatusResponse> {
  return invoke("get_mcp_status");
}

export function getMcpClientConfig(client: string): Promise<McpClientConfig> {
  return invoke("get_mcp_client_config", { client });
}
