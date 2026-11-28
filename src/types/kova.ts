export interface KernelInfo {
  version: string;
  os: string;
  arch: string;
  homeDir: string;
  userModulesDir: string;
  builtinModulesDir: string;
  extraModuleDirs: string[];
  defaultProjectsDir: string;
}

export type ExecutionScope =
  | { kind: "project"; projectId: string }
  | { kind: "global"; cwd?: string | null };

export type ModuleScope = "project" | "global" | "both";

export type ModuleCategory =
  | "software"
  | "hardware"
  | "office-docs"
  | "dev-docs"
  | "utility";

export interface ProjectTemplate {
  id: string;
  name: string;
  description: string;
  category: "software" | "hardware" | string;
  tags: string[];
  icon: string;
  defaultGitInit: boolean;
}

export interface ProjectRecord {
  id: string;
  name: string;
  rootPath: string;
  createdAt: string;
  lastOpenedAt: string;
  pinned: boolean;
}

export interface FileEntry {
  name: string;
  relativePath: string;
  isDir: boolean;
  size: number;
  modifiedAt: string | null;
}

export interface ProjectOverviewSummary {
  entries: FileEntry[];
  hasGit: boolean;
  totalTopEntries: number;
}

export interface SelectOption {
  label: string;
  value: string;
}

export interface FileFilter {
  name: string;
  extensions: string[];
}

export interface ActionInputDef {
  name: string;
  label: string;
  type:
    | "text"
    | "textarea"
    | "select"
    | "boolean"
    | "file"
    | "files"
    | "dir"
    | "dynamicSelect"
    | "path"
    | string;
  required: boolean;
  defaultValue?: unknown;
  placeholder?: string;
  options: SelectOption[];
  filters?: FileFilter[];
  optionsQuery?: string | null;
}

export interface ModuleActionDef {
  id: string;
  label: string;
  description?: string;
  group?: string;
  icon?: string;
  danger: boolean;
  confirmMessage?: string;
  inputs: ActionInputDef[];
  kind: "exec" | "pipeline" | "script";
  stream: boolean;
  recordActivity: boolean;
}

export interface ModuleManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  icon: string;
  ui: "declarative" | "git" | string;
  author?: string;
  scope: ModuleScope;
  category: ModuleCategory;
  os: string[];
  entry?: string;
  actions: ModuleActionDef[];
}

export interface LoadedModule {
  manifest: ModuleManifest;
  dir: string;
  source: "builtin" | "user" | "linked";
  enabled: boolean;
  matched: boolean;
  matchReason?: string;
  compatible: boolean;
  incompatibilityReason?: string | null;
}

export interface OfficialCatalogEntry {
  id: string;
  name: string;
  version: string;
  description: string;
  icon: string;
  scope: ModuleScope;
  category: ModuleCategory;
  os: string[];
  compatible: boolean;
  comingSoon: boolean;
  installed: boolean;
  enabled: boolean;
  downloadUrl?: string | null;
}

export interface WorkspaceContext {
  project: ProjectRecord;
  overview: ProjectOverviewSummary;
  modules: LoadedModule[];
}

export interface ActionArtifact {
  path: string;
  label: string;
  kind: string;
}

export interface ActionTable {
  columns: string[];
  rows: string[][];
}

export interface ActionResult {
  ok: boolean;
  summary?: string;
  stdout: string;
  stderr: string;
  data?: unknown;
  runId?: string;
  durationMs: number;
  artifacts?: ActionArtifact[];
  table?: ActionTable | null;
  previewMarkdown?: string | null;
}

export type TaskStatus = "running" | "succeeded" | "failed" | "cancelled";

export interface TaskRunRecord {
  runId: string;
  projectId?: string;
  moduleId?: string;
  actionId?: string;
  title: string;
  commandDisplay: string;
  cwd: string;
  status: TaskStatus;
  exitCode?: number | null;
  durationMs: number;
  outputTail: string;
  startedAt: string;
  finishedAt?: string | null;
}

export type KernelEvent =
  | { type: "taskStarted"; run: TaskRunRecord }
  | {
      type: "taskOutput";
      runId: string;
      stream: "stdout" | "stderr" | "system";
      line: string;
      timestamp: string;
    }
  | { type: "taskFinished"; run: TaskRunRecord }
  | { type: "projectFsChanged"; projectId: string; paths: string[] }
  | { type: "modulesReloaded"; count: number }
  | { type: "notification"; level: string; title: string; message: string }
  // M3 events
  | { type: "ptyOutput"; sessionId: string; data: string }
  | { type: "ptyExit"; sessionId: string; exitCode?: number | null }
  | { type: "serviceStatusChanged"; projectId: string; service: ServiceInfo }
  | {
      type: "serviceLog";
      projectId: string;
      serviceId: string;
      stream: "stdout" | "stderr" | "system";
      line: string;
      timestamp: string;
    }
  | {
      type: "diagnosticsUpdated";
      projectId?: string | null;
      errorCount: number;
      warningCount: number;
      total: number;
    }
  | {
      type: "serialData";
      port: string;
      timestamp: string;
      text: string;
      hex: string;
      byteCount: number;
      samples: WaveformSample[];
    }
  | {
      type: "serialStatusChanged";
      port: string;
      status: string;
      message?: string | null;
    }
  // M4 events
  | {
      type: "mcpActivity";
      method: string;
      totalRequests: number;
      activeClients: number;
      timestamp: string;
    };

// ---- Git Topology Types ----

export interface GitFileChange {
  path: string;
  origPath?: string | null;
  status: string;
  kind: "staged" | "unstaged" | "untracked" | "conflicted";
  additions: number;
  deletions: number;
  binary: boolean;
}

export interface GitRemote {
  name: string;
  fetchUrl: string;
  pushUrl: string;
}

export interface GitBranch {
  name: string;
  fullName: string;
  isRemote: boolean;
  isHead: boolean;
  oid: string;
  upstream: string | null;
  ahead: number;
  behind: number;
  subject: string;
}

export interface GitTag {
  name: string;
  oid: string;
}

export interface GitStash {
  index: number;
  ref: string;
  message: string;
  relativeTime: string;
}

export interface GitCommitRef {
  kind: "head" | "detached" | "local" | "remote" | "tag";
  name: string;
  isHead: boolean;
}

export interface GitCommitNode {
  hash: string;
  shortHash: string;
  parents: string[];
  authorName: string;
  authorEmail: string;
  relativeTime: string;
  timestamp: number;
  subject: string;
  refs: GitCommitRef[];
}

export interface GitTopologyData {
  isRepo: boolean;
  hasCommits: boolean;
  headBranch: string | null;
  headOid: string | null;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  inProgressOp: "merge" | "rebase" | "cherry-pick" | null;
  mainlineBranch: string | null;
  mainlineHashes: string[];
  remotes: GitRemote[];
  branches: GitBranch[];
  tags: GitTag[];
  stashes: GitStash[];
  changes: {
    staged: GitFileChange[];
    unstaged: GitFileChange[];
    untracked: GitFileChange[];
    conflicted: GitFileChange[];
    totalCount: number;
    totalAdditions: number;
    totalDeletions: number;
  };
  commits: GitCommitNode[];
  userConfig: { name: string; email: string };
}

export interface GitCommitFileStat {
  status: string;
  path: string;
  origPath?: string | null;
  additions: number;
  deletions: number;
  binary: boolean;
}

export interface GitCommitDetail {
  hash: string;
  shortHash: string;
  parents: string[];
  authorName: string;
  authorEmail: string;
  dateIso: string;
  relativeTime: string;
  subject: string;
  body: string;
  files: GitCommitFileStat[];
  totalAdditions: number;
  totalDeletions: number;
  selectedFile: string | null;
  diff: string;
}

export interface GitFileDiff {
  path: string;
  diff: string;
  isUntracked: boolean;
}

// ---- M2: Universal Read-Only Preview, Diff & Conversion Types ----

export interface PreviewOptions {
  startLine?: number;
  lineCount?: number;
  hexOffset?: number;
  hexLength?: number;
  sqliteTable?: string;
  sqliteOffset?: number;
  sheetName?: string;
  compileTypst?: boolean;
  maxRows?: number;
}

export interface HeadingItem {
  level: number;
  text: string;
  anchor: string;
  line?: number | null;
}

export interface SpreadsheetSheet {
  name: string;
  columns: string[];
  rows: string[][];
  totalRows: number;
  truncated: boolean;
}

export interface PresentationSlide {
  index: number;
  title: string;
  texts: string[];
}

export interface HexLine {
  address: string;
  hexBytes: string;
  ascii: string;
}

export interface ElfSection {
  name: string;
  address: string;
  size: number;
  flags: string;
  region: string;
}

export interface ElfSymbol {
  name: string;
  address: string;
  size: number;
  kind: string;
}

export interface IocPin {
  pin: string;
  signal: string;
  mode: string;
  label: string;
}

export interface SqliteTableInfo {
  name: string;
  kind: string;
  rowCount: number;
}

export interface ArchiveEntry {
  path: string;
  isDir: boolean;
  compressedSize: number;
  uncompressedSize: number;
}

export type PreviewPayload =
  | {
      kind: "code";
      language: string;
      text: string;
      startLine: number;
      lineCount: number;
      totalLines: number;
      truncated: boolean;
      byteSize: number;
      encoding: string;
    }
  | {
      kind: "structuredData";
      format: string;
      rawText: string;
      parsedJson?: unknown;
      tablePreview?: SpreadsheetSheet | null;
      parseError?: string | null;
      truncated: boolean;
    }
  | {
      kind: "htmlSandbox";
      previewUrl: string;
      interactiveUrl: string;
      rawHtml: string;
      baseDir: string;
      truncated: boolean;
    }
  | {
      kind: "markdown";
      format: string;
      rawText: string;
      headings: HeadingItem[];
      compiledPdfUrl?: string | null;
      canCompile: boolean;
      compileHint?: string | null;
      truncated: boolean;
    }
  | {
      kind: "pdf";
      previewUrl: string;
      pageCount?: number | null;
      extractedText?: string | null;
      textExtractAvailable: boolean;
    }
  | {
      kind: "officeDocument";
      format: string;
      htmlPreview: string;
      markdownText: string;
      plainText: string;
      headings: HeadingItem[];
      metadata: Record<string, string>;
      warnings: string[];
    }
  | {
      kind: "spreadsheet";
      format: string;
      sheets: SpreadsheetSheet[];
    }
  | {
      kind: "presentation";
      format: string;
      slides: PresentationSlide[];
      pdfPreviewUrl?: string | null;
      warnings: string[];
    }
  | {
      kind: "image";
      previewUrl: string;
      width?: number | null;
      height?: number | null;
      mime: string;
      byteSize: number;
      rawSvg?: string | null;
    }
  | {
      kind: "hexDump";
      format: string;
      offset: number;
      length: number;
      totalBytes: number;
      lines: HexLine[];
      summary?: string | null;
    }
  | {
      kind: "elfSummary";
      arch: string;
      endian: string;
      bits: number;
      elfType: string;
      entryPoint: string;
      sections: ElfSection[];
      flashBytes: number;
      ramBytes: number;
      topSymbols: ElfSymbol[];
    }
  | {
      kind: "stm32Ioc";
      mcuName: string;
      mcuFamily: string;
      projectName: string;
      pins: IocPin[];
      peripherals: string[];
      rawText: string;
    }
  | {
      kind: "hardwareCad";
      format: string;
      summary: string;
      layers: string[];
      metadata: Record<string, string>;
      rawText: string;
      truncated: boolean;
      svgPreviewUrl?: string | null;
    }
  | {
      kind: "sqliteSummary";
      tables: SqliteTableInfo[];
      activeTable?: string | null;
      columns: string[];
      rows: string[][];
      totalRows: number;
      offset: number;
      truncated: boolean;
    }
  | {
      kind: "archiveTree";
      format: string;
      totalEntries: number;
      totalUncompressed: number;
      totalCompressed: number;
      entries: ArchiveEntry[];
      truncated: boolean;
    }
  | {
      kind: "unsupportedSpecial";
      reason: string;
      mimeGuess: string;
      byteSize: number;
      sha256Prefix: string;
      hexHead: string;
    };

export interface PreviewResponse {
  path: string;
  fileName: string;
  byteSize: number;
  modifiedAt?: string | null;
  mime: string;
  payload: PreviewPayload;
}

export interface InlineDiffSegment {
  kind: "equal" | "add" | "del" | string;
  text: string;
}

export interface DiffLineItem {
  kind: "equal" | "add" | "del" | "hunk" | string;
  oldLine?: number | null;
  newLine?: number | null;
  text: string;
  inlineSegments: InlineDiffSegment[];
}

export interface StructuredDiffItem {
  path: string;
  kind: "added" | "removed" | "changed" | string;
  before?: string | null;
  after?: string | null;
}

export interface DiffResponse {
  leftLabel: string;
  rightLabel: string;
  mode: "text" | "structured" | "document" | "binary" | string;
  fileType: string;
  unifiedDiff: string;
  lines: DiffLineItem[];
  structuredChanges: StructuredDiffItem[];
  additions: number;
  deletions: number;
  unchanged: number;
  truncated: boolean;
  warnings: string[];
}

export interface ToolchainInfo {
  id: string;
  name: string;
  category: string;
  available: boolean;
  path?: string | null;
  version?: string | null;
  supportedOs: string[];
  installHint: string;
}

export interface ConvertRequest {
  inputPaths: string[];
  outputDir?: string | null;
  outputPath?: string | null;
  targetFormat: string;
  overwrite?: boolean;
  options?: Record<string, unknown>;
}

export interface ConvertItemResult {
  inputPath: string;
  outputPath?: string | null;
  ok: boolean;
  engine: string;
  message: string;
  byteSize?: number | null;
}

export interface ConvertResponse {
  ok: boolean;
  total: number;
  succeeded: number;
  failed: number;
  items: ConvertItemResult[];
}

export interface TranspileRequest {
  inputPath?: string | null;
  inputText?: string | null;
  inputFormat?: string | null;
  targetFormat: string;
  outputPath?: string | null;
  title?: string | null;
  overwrite?: boolean;
}

export interface TranspileResponse {
  ok: boolean;
  detectedInputFormat: string;
  targetFormat: string;
  outputPath?: string | null;
  outputText?: string | null;
  byteSize: number;
  summary: string;
}

// ---- M3: PTY Terminal, Services, Diagnostics & Hardware Types ----

export interface ShellInfo {
  id: string;
  name: string;
  path: string;
  args: string[];
  isDefault: boolean;
}

export interface PtyCreateRequest {
  projectId?: string | null;
  cwd?: string | null;
  shell?: string | null;
  title?: string | null;
  cols?: number;
  rows?: number;
  env?: Record<string, string>;
}

export interface PtySessionInfo {
  sessionId: string;
  projectId?: string | null;
  title: string;
  shell: string;
  shellPath: string;
  cwd: string;
  cols: number;
  rows: number;
  alive: boolean;
  exitCode?: number | null;
  createdAt: string;
}

export interface PtySnapshot {
  session: PtySessionInfo;
  rawBuffer: string;
  totalBytes: number;
}

export type ServiceStatus = "stopped" | "starting" | "running" | "stopping" | "failed";
export type HealthStatus = "unknown" | "passing" | "failing";

export type HealthProbe =
  | { kind: "tcp"; host: string; port: number }
  | { kind: "http"; url: string }
  | { kind: "docker"; service: string; composeFile: string };

export interface ServiceDefinition {
  id: string;
  name: string;
  kind: "frontend" | "backend" | "database" | "docker" | "worker" | "build" | string;
  source: string;
  command: string;
  args: string[];
  cwd: string;
  ports: number[];
  dependsOn: string[];
  healthProbe?: HealthProbe | null;
  env: Record<string, string>;
  description: string;
}

export interface PortOwnerInfo {
  port: number;
  pid: number;
  processName: string;
  user?: string | null;
  address?: string | null;
}

export interface ServiceInfo {
  definition: ServiceDefinition;
  projectId: string;
  status: ServiceStatus;
  health: HealthStatus;
  pid?: number | null;
  exitCode?: number | null;
  startedAt?: string | null;
  lastError?: string | null;
  portConflicts: PortOwnerInfo[];
}

export interface ServiceLogEntry {
  serviceId: string;
  stream: "stdout" | "stderr" | "system";
  line: string;
  timestamp: string;
}

export type DiagnosticSeverity = "error" | "warning";

export interface DiagnosticItem {
  id: string;
  fingerprint: string;
  projectId?: string | null;
  source: "service" | "task" | "terminal" | string;
  serviceId?: string | null;
  severity: DiagnosticSeverity;
  filePath?: string | null;
  line?: number | null;
  col?: number | null;
  message: string;
  rawSnippet: string;
  count: number;
  firstSeen: string;
  lastSeen: string;
}

export interface DiagnosticsSummary {
  errorCount: number;
  warningCount: number;
  total: number;
}

export interface SerialPortInfo {
  portName: string;
  portType: "usb" | "bluetooth" | "pci" | "unknown" | string;
  vid?: number | null;
  pid?: number | null;
  manufacturer?: string | null;
  product?: string | null;
  serialNumber?: string | null;
  isOpen: boolean;
  leasedForFlash: boolean;
}

export interface SerialOpenConfig {
  portName: string;
  baudRate: number;
  dataBits: number;
  parity: "none" | "odd" | "even" | string;
  stopBits: number;
}

export interface WaveformSample {
  channel: string;
  value: number;
  timestampMs: number;
}

export interface SerialLogChunk {
  timestamp: string;
  text: string;
  hex: string;
  byteCount: number;
}

export interface HardwareToolchainInfo {
  id: string;
  name: string;
  category: "framework" | "flasher" | "compiler" | "debugger" | string;
  available: boolean;
  path?: string | null;
  version?: string | null;
  supportedOs: string[];
  installHint: string;
}

export interface FlashLeaseRequest {
  portName?: string | null;
  tool: string;
  args?: string[];
  cwd?: string | null;
  projectId?: string | null;
  firmwarePath?: string | null;
  chip?: string | null;
  baudRate?: number | null;
  flashOffset?: string | null;
  captureAfterMs?: number;
}

export interface FlashLeaseResult {
  flashOk: boolean;
  monitorWasActive: boolean;
  monitorRestored: boolean;
  restoreError?: string | null;
  toolUsed: string;
  commandDisplay: string;
  exitCode?: number | null;
  stdout: string;
  stderr: string;
  durationMs: number;
  bootLogTail: string;
}

// ---- M4: Local Shared Host IPC & MCP Types ----

export interface IpcHostStatus {
  online: boolean;
  endpoint: string;
  pid: number;
  version: string;
  mode: "desktop-host" | "standalone" | string;
  totalRequests: number;
  activeClients: number;
  lastRequestAt?: string | null;
  lastMethod?: string | null;
  startedAt: string;
}

export interface McpToolSummary {
  name: string;
  ipcMethod: string;
  maxBytes: number;
  summary: string;
}

export interface McpStatusResponse {
  host: IpcHostStatus;
  hostError?: string | null;
  binaryPath: string;
  binaryFound: boolean;
  tools: McpToolSummary[];
  supportedClients: string[];
}

export interface McpClientConfig {
  client: string;
  displayName: string;
  configFormat: "json" | "toml" | string;
  configPathHint: string;
  snippet: string;
  cliCommand?: string | null;
  verifyCommand: string;
  notes: string;
}
