import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { isTauriRuntime, kovaApi, KovaRpcError, nativeBridge } from "../api/daemon";
import type {
  ApprovalDecision,
  ApprovalRequest,
  ArtifactRecord,
  AuditRecord,
  CheckSpec,
  ConnectionRecord,
  DaemonStatusResp,
  DiagnosticItem,
  DynamicMcpTool,
  EventEnvelope,
  ExecutionScope,
  LocalDbCandidate,
  LogEntry,
  ModuleInfo,
  PipelineRun,
  PtyCommandBlock,
  PtySessionInfo,
  RenderIr,
  ServiceRuntimeStatus,
  StreamStatePayload,
  TestReport,
  WorkspaceRecord,
  WorktreeRecord,
} from "../types/protocol";

export type WorkspaceTab = "cockpit" | "runtime" | "database" | "terminal" | "git";
export type ThemeMode = "dark" | "light";
export type DrawerTab = "logs" | "audit" | "activity";

export interface ToastMessage {
  id: string;
  level: "ok" | "warn" | "err" | "info";
  title: string;
  detail?: string;
}

export interface QuickPreviewModalState {
  title: string;
  ir: RenderIr;
  highlightLine?: number;
}

type PtyOutputHandler = (dataBase64: string, seq: number) => void;
type PtyBlockHandler = (block: PtyCommandBlock) => void;

export interface KovaStoreValue {
  // Connection & seq sync
  connectionStatus: "connected" | "reconnecting" | "disconnected";
  connectionError: string | null;
  daemonStatus: DaemonStatusResp | null;
  lastSeq: number;
  isSyncing: boolean;
  workspaceRevision: number;

  // Scope
  workspaces: WorkspaceRecord[];
  worktrees: WorktreeRecord[];
  activeScope: ExecutionScope;
  activeWorkspace: WorkspaceRecord | null;
  activeWorktree: WorktreeRecord | null;
  setActiveScope: (scope: ExecutionScope) => void;
  openWorkspaceFolder: (explicitPath?: string) => Promise<void>;

  // Live kernel entities
  services: ServiceRuntimeStatus[];
  connections: ConnectionRecord[];
  diagnostics: DiagnosticItem[];
  checks: CheckSpec[];
  recentChecks: TestReport[];
  pipelineRuns: PipelineRun[];
  ptys: PtySessionInfo[];
  ptyBlocksBySession: Record<string, PtyCommandBlock[]>;
  artifacts: ArtifactRecord[];
  modules: ModuleInfo[];
  mcpTools: DynamicMcpTool[];
  pendingApprovals: ApprovalRequest[];
  logs: LogEntry[];
  auditRecords: AuditRecord[];

  // UI Shell state
  activeTab: WorkspaceTab;
  setActiveTab: (tab: WorkspaceTab) => void;
  theme: ThemeMode;
  toggleTheme: () => void;
  preferredIde: string;
  setPreferredIde: (ide: string) => void;
  terminalFont: string;
  setTerminalFont: (font: string) => void;

  commandPaletteOpen: boolean;
  setCommandPaletteOpen: (open: boolean) => void;
  bottomDrawerOpen: boolean;
  setBottomDrawerOpen: (open: boolean) => void;
  bottomDrawerTab: DrawerTab;
  setBottomDrawerTab: (tab: DrawerTab) => void;
  mcpModalOpen: boolean;
  setMcpModalOpen: (open: boolean) => void;
  modulesModalOpen: boolean;
  setModulesModalOpen: (open: boolean) => void;
  quitModalOpen: boolean;
  setQuitModalOpen: (open: boolean) => void;
  connectionModalState: { open: boolean; prefill?: LocalDbCandidate };
  openConnectionModal: (prefill?: LocalDbCandidate) => void;
  closeConnectionModal: () => void;
  quickPreview: QuickPreviewModalState | null;
  setQuickPreview: (state: QuickPreviewModalState | null) => void;
  previewFileAtLocation: (filePath: string, line?: number) => Promise<void>;

  // Actions & helpers
  syncSnapshot: () => Promise<void>;
  refreshWorktrees: (projectId?: string) => Promise<void>;
  refreshAudit: () => Promise<void>;
  reconnectDaemon: () => Promise<void>;
  decideApproval: (approvalId: string, approve: boolean) => Promise<ApprovalRequest>;
  waitForApprovalDecision: (approvalId: string) => Promise<ApprovalDecision>;
  subscribePtyOutput: (sessionId: string, handler: PtyOutputHandler) => () => void;
  subscribePtyBlock: (sessionId: string, handler: PtyBlockHandler) => () => void;
  clearLogs: () => void;
  toasts: ToastMessage[];
  pushToast: (level: ToastMessage["level"], title: string, detail?: string) => void;
  dismissToast: (id: string) => void;
}

const KovaContext = createContext<KovaStoreValue | null>(null);

const MAX_LOG_ENTRIES = 1000;

function loadStoredString(key: string, fallback: string): string {
  try {
    return localStorage.getItem(key) || fallback;
  } catch {
    return fallback;
  }
}

export const KovaProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [connectionStatus, setConnectionStatus] = useState<
    "connected" | "reconnecting" | "disconnected"
  >("reconnecting");
  const [connectionError, setConnectionError] = useState<string | null>(null);
  const [daemonStatus, setDaemonStatus] = useState<DaemonStatusResp | null>(null);
  const [lastSeq, setLastSeq] = useState(0);
  const [isSyncing, setIsSyncing] = useState(false);
  const [workspaceRevision, setWorkspaceRevision] = useState(0);

  const [workspaces, setWorkspaces] = useState<WorkspaceRecord[]>([]);
  const [worktrees, setWorktrees] = useState<WorktreeRecord[]>([]);
  const [activeScope, setActiveScopeState] = useState<ExecutionScope>({ kind: "global" });

  const [services, setServices] = useState<ServiceRuntimeStatus[]>([]);
  const [connections, setConnections] = useState<ConnectionRecord[]>([]);
  const [diagnostics, setDiagnostics] = useState<DiagnosticItem[]>([]);
  const [checks, setChecks] = useState<CheckSpec[]>([]);
  const [recentChecks, setRecentChecks] = useState<TestReport[]>([]);
  const [pipelineRuns, setPipelineRuns] = useState<PipelineRun[]>([]);
  const [ptys, setPtys] = useState<PtySessionInfo[]>([]);
  const [ptyBlocksBySession, setPtyBlocksBySession] = useState<Record<string, PtyCommandBlock[]>>(
    {},
  );
  const [artifacts, setArtifacts] = useState<ArtifactRecord[]>([]);
  const [modules, setModules] = useState<ModuleInfo[]>([]);
  const [mcpTools, setMcpTools] = useState<DynamicMcpTool[]>([]);
  const [pendingApprovals, setPendingApprovals] = useState<ApprovalRequest[]>([]);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [auditRecords, setAuditRecords] = useState<AuditRecord[]>([]);

  const [activeTab, setActiveTab] = useState<WorkspaceTab>("cockpit");
  const [theme, setTheme] = useState<ThemeMode>(() =>
    loadStoredString("kova.theme", "dark") === "light" ? "light" : "dark",
  );
  const [preferredIde, setPreferredIdeState] = useState(() =>
    loadStoredString("kova.preferredIde", ""),
  );
  const [terminalFont, setTerminalFontState] = useState(() =>
    loadStoredString("kova.terminalFont", ""),
  );

  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [bottomDrawerOpen, setBottomDrawerOpen] = useState(false);
  const [bottomDrawerTab, setBottomDrawerTab] = useState<DrawerTab>("logs");
  const [mcpModalOpen, setMcpModalOpen] = useState(false);
  const [modulesModalOpen, setModulesModalOpen] = useState(false);
  const [quitModalOpen, setQuitModalOpen] = useState(false);
  const [connectionModalState, setConnectionModalState] = useState<{
    open: boolean;
    prefill?: LocalDbCandidate;
  }>({ open: false });
  const [quickPreview, setQuickPreview] = useState<QuickPreviewModalState | null>(null);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const ptyOutputListeners = useRef(new Map<string, Set<PtyOutputHandler>>());
  const ptyBlockListeners = useRef(new Map<string, Set<PtyBlockHandler>>());
  const approvalWaiters = useRef(new Map<string, Array<(decision: ApprovalDecision) => void>>());
  const activeScopeRef = useRef<ExecutionScope>(activeScope);
  activeScopeRef.current = activeScope;

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const pushToast = useCallback(
    (level: ToastMessage["level"], title: string, detail?: string) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setToasts((prev) => [...prev.slice(-4), { id, level, title, detail }]);
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, 4800);
    },
    [],
  );

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    try {
      localStorage.setItem("kova.theme", theme);
    } catch {
      // ignore storage errors
    }
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === "dark" ? "light" : "dark"));
  }, []);

  const setPreferredIde = useCallback((ide: string) => {
    setPreferredIdeState(ide);
    try {
      localStorage.setItem("kova.preferredIde", ide);
    } catch {
      // ignore
    }
  }, []);

  const setTerminalFont = useCallback((font: string) => {
    setTerminalFontState(font);
    try {
      localStorage.setItem("kova.terminalFont", font);
    } catch {
      // ignore
    }
  }, []);

  const refreshWorktrees = useCallback(async (projectId?: string) => {
    if (!isTauriRuntime()) return;
    try {
      const res = await kovaApi.worktreeList(projectId);
      setWorktrees(res.worktrees);
    } catch {
      // ignore non-fatal worktree refresh error
    }
  }, []);

  const refreshAudit = useCallback(async () => {
    if (!isTauriRuntime()) return;
    try {
      const res = await kovaApi.auditList(120);
      setAuditRecords(res.records);
    } catch {
      // ignore
    }
  }, []);

  const syncSnapshot = useCallback(async () => {
    if (!isTauriRuntime()) {
      setConnectionStatus("disconnected");
      setConnectionError("Not running inside Tauri desktop runtime.");
      return;
    }
    setIsSyncing(true);
    try {
      const status = await kovaApi.daemonStatus();
      setDaemonStatus(status);
      setLastSeq((prev) => Math.max(prev, status.eventSeq));
      setConnectionStatus("connected");
      setConnectionError(null);

      const [overviewRes, checkRes, artRes, modRes, mcpRes, apprRes, auditRes, wtRes] =
        await Promise.all([
          kovaApi.workspaceOverview(),
          kovaApi.checkList().catch(() => ({ checks: [] as CheckSpec[], reports: [] as TestReport[] })),
          kovaApi.artifactList(100).catch(() => ({ artifacts: [] as ArtifactRecord[] })),
          kovaApi.moduleList().catch(() => ({ modules: [] as ModuleInfo[] })),
          kovaApi.mcpToolsList().catch(() => ({ tools: [] as DynamicMcpTool[] })),
          kovaApi.approvalList(true).catch(() => ({ approvals: [] as ApprovalRequest[] })),
          kovaApi.auditList(100).catch(() => ({ records: [] as AuditRecord[] })),
          kovaApi.worktreeList().catch(() => ({ worktrees: [] as WorktreeRecord[] })),
        ]);

      setWorkspaces(overviewRes.workspaces);
      setServices(overviewRes.services);
      setConnections(overviewRes.connections);
      setDiagnostics(overviewRes.openDiagnostics);
      setRecentChecks(overviewRes.recentChecks);
      setPtys(overviewRes.activePtys);
      setChecks(checkRes.checks);
      setArtifacts(artRes.artifacts);
      setModules(modRes.modules);
      setMcpTools(mcpRes.tools);
      setPendingApprovals(apprRes.approvals);
      setAuditRecords(auditRes.records);
      setWorktrees(wtRes.worktrees);

      // Select first workspace automatically if currently Global with no explicit choice and workspaces exist
      setActiveScopeState((curr) => {
        if (curr.kind === "global" && overviewRes.workspaces.length > 0) {
          return { kind: "project", projectId: overviewRes.workspaces[0].id };
        }
        if (
          curr.kind === "project" &&
          !overviewRes.workspaces.some((w) => w.id === curr.projectId)
        ) {
          return overviewRes.workspaces.length > 0
            ? { kind: "project", projectId: overviewRes.workspaces[0].id }
            : { kind: "global" };
        }
        return curr;
      });
    } catch (err) {
      setConnectionStatus("disconnected");
      setConnectionError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSyncing(false);
    }
  }, []);

  const handleKernelEvent = useCallback(
    (env: EventEnvelope) => {
      setLastSeq((prev) => Math.max(prev, env.seq));
      const ev = env.payload;

      switch (ev.kind) {
        case "serviceStateChanged":
          setServices((prev) => {
            const idx = prev.findIndex((s) => s.specId === ev.status.specId);
            if (idx >= 0) {
              const next = [...prev];
              next[idx] = ev.status;
              return next;
            }
            return [...prev, ev.status];
          });
          break;

        case "pipelineUpdated":
          setPipelineRuns((prev) => {
            const idx = prev.findIndex((r) => r.runId === ev.run.runId);
            if (idx >= 0) {
              const next = [...prev];
              next[idx] = ev.run;
              return next;
            }
            return [ev.run, ...prev].slice(0, 50);
          });
          break;

        case "checkCompleted":
          setRecentChecks((prev) => [ev.report, ...prev.filter((r) => r.runId !== ev.report.runId)].slice(0, 40));
          break;

        case "logAppended":
          setLogs((prev) => {
            const next = [...prev, ev.entry];
            return next.length > MAX_LOG_ENTRIES ? next.slice(next.length - MAX_LOG_ENTRIES) : next;
          });
          break;

        case "diagnosticUpserted":
          setDiagnostics((prev) => {
            const idx = prev.findIndex((d) => d.id === ev.diagnostic.id);
            if (idx >= 0) {
              const next = [...prev];
              next[idx] = ev.diagnostic;
              return next;
            }
            return [ev.diagnostic, ...prev];
          });
          break;

        case "diagnosticResolved":
          setDiagnostics((prev) => prev.filter((d) => d.id !== ev.diagnosticId));
          break;

        case "ptyOutput": {
          const handlers = ptyOutputListeners.current.get(ev.sessionId);
          if (handlers) {
            handlers.forEach((fn) => fn(ev.dataBase64, env.seq));
          }
          break;
        }

        case "ptyCommandFinished": {
          const block = ev.block;
          setPtyBlocksBySession((prev) => {
            const list = prev[block.sessionId] ?? [];
            const next = [block, ...list.filter((b) => b.id !== block.id)].slice(0, 50);
            return { ...prev, [block.sessionId]: next };
          });
          const handlers = ptyBlockListeners.current.get(block.sessionId);
          if (handlers) {
            handlers.forEach((fn) => fn(block));
          }
          break;
        }

        case "ptyExited":
          setPtys((prev) =>
            prev.map((p) => (p.sessionId === ev.sessionId ? { ...p, running: false } : p)),
          );
          break;

        case "approvalCreated":
          setPendingApprovals((prev) => {
            if (prev.some((a) => a.approvalId === ev.request.approvalId)) return prev;
            return [ev.request, ...prev];
          });
          break;

        case "approvalDecided": {
          setPendingApprovals((prev) => prev.filter((a) => a.approvalId !== ev.approvalId));
          const waiters = approvalWaiters.current.get(ev.approvalId);
          if (waiters) {
            approvalWaiters.current.delete(ev.approvalId);
            waiters.forEach((resolve) => resolve(ev.decision));
          }
          break;
        }

        case "workspaceChanged":
          setWorkspaceRevision((r) => r + 1);
          break;

        case "moduleStateChanged":
          setModules((prev) =>
            prev.map((m) =>
              m.manifest.id === ev.moduleId ? { ...m, enabled: ev.enabled } : m,
            ),
          );
          void kovaApi
            .mcpToolsList()
            .then((r) => setMcpTools(r.tools))
            .catch(() => {});
          break;

        case "daemonShuttingDown":
          setConnectionStatus("disconnected");
          setConnectionError("kovad daemon is shutting down.");
          break;
      }
    },
    [],
  );

  // Boot initial snapshot + subscribe to Tauri seq event stream and menu shortcuts
  useEffect(() => {
    if (!isTauriRuntime()) {
      setConnectionStatus("disconnected");
      return;
    }

    let disposed = false;
    const unlisteners: Array<() => void> = [];

    void (async () => {
      const [uEv, uStream, uQuit, uCmd] = await Promise.all([
        nativeBridge.listenEvents((env) => {
          if (!disposed) handleKernelEvent(env);
        }),
        nativeBridge.listenStreamState((st: StreamStatePayload) => {
          if (disposed) return;
          if (st.status === "connected") {
            setConnectionStatus("connected");
            setConnectionError(null);
            void syncSnapshot();
          } else if (st.status === "cursorExpired") {
            setConnectionStatus("connected");
            setConnectionError(null);
            pushToast("info", "Event stream resynced", "Cursor expired; reloaded full snapshot.");
            void syncSnapshot();
          } else if (st.status === "reconnecting") {
            setConnectionStatus("reconnecting");
            setConnectionError(st.error ?? null);
          } else {
            setConnectionStatus("disconnected");
            setConnectionError(st.error ?? "kovad disconnected");
          }
        }),
        nativeBridge.listenQuitRequested(() => {
          if (!disposed) setQuitModalOpen(true);
        }),
        nativeBridge.listenCommandPalette(() => {
          if (!disposed) setCommandPaletteOpen((open) => !open);
        }),
      ]);

      if (disposed) {
        uEv();
        uStream();
        uQuit();
        uCmd();
        return;
      }
      unlisteners.push(uEv, uStream, uQuit, uCmd);

      await syncSnapshot();
    })();

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, [handleKernelEvent, pushToast, syncSnapshot]);

  // Global keyboard shortcuts: Cmd/Ctrl+K (Command Palette), Cmd/Ctrl+J (Bottom Drawer), Cmd/Ctrl+1..5 (Workspaces)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (!mod) return;
      const key = e.key.toLowerCase();
      if (key === "k") {
        e.preventDefault();
        setCommandPaletteOpen((prev) => !prev);
      } else if (key === "j") {
        e.preventDefault();
        setBottomDrawerOpen((prev) => !prev);
      } else if (!e.shiftKey && !e.altKey) {
        if (key === "1") {
          e.preventDefault();
          setActiveTab("cockpit");
        } else if (key === "2") {
          e.preventDefault();
          setActiveTab("runtime");
        } else if (key === "3") {
          e.preventDefault();
          setActiveTab("database");
        } else if (key === "4") {
          e.preventDefault();
          setActiveTab("terminal");
        } else if (key === "5") {
          e.preventDefault();
          setActiveTab("git");
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const setActiveScope = useCallback((scope: ExecutionScope) => {
    setActiveScopeState(scope);
  }, []);

  const openWorkspaceFolder = useCallback(
    async (explicitPath?: string) => {
      try {
        const picked = explicitPath ?? (await nativeBridge.pickDirectory("Open Project Workspace"));
        if (!picked) return;
        const res = await kovaApi.workspaceOpen(picked);
        setWorkspaces((prev) => {
          const filtered = prev.filter((w) => w.id !== res.workspace.id);
          return [res.workspace, ...filtered];
        });
        setActiveScopeState({ kind: "project", projectId: res.workspace.id });
        pushToast(
          "ok",
          `Opened workspace ${res.workspace.name}`,
          res.detections.length > 0
            ? `Detected ${res.detections.length} module match(es).`
            : res.workspace.rootPath,
        );
        await syncSnapshot();
      } catch (err) {
        pushToast("err", "Failed opening workspace", err instanceof Error ? err.message : String(err));
      }
    },
    [pushToast, syncSnapshot],
  );

  const reconnectDaemon = useCallback(async () => {
    setConnectionStatus("reconnecting");
    try {
      await nativeBridge.reconnect();
      await syncSnapshot();
      pushToast("ok", "Connected to kovad");
    } catch (err) {
      setConnectionStatus("disconnected");
      setConnectionError(err instanceof Error ? err.message : String(err));
      pushToast("err", "Reconnect failed", err instanceof Error ? err.message : String(err));
    }
  }, [pushToast, syncSnapshot]);

  const decideApproval = useCallback(
    async (approvalId: string, approve: boolean): Promise<ApprovalRequest> => {
      const updated = await kovaApi.approvalDecide(approvalId, approve);
      setPendingApprovals((prev) => prev.filter((a) => a.approvalId !== approvalId));
      const waiters = approvalWaiters.current.get(approvalId);
      if (waiters) {
        approvalWaiters.current.delete(approvalId);
        waiters.forEach((resolve) => resolve(updated.decision));
      }
      pushToast(
        approve ? "ok" : "warn",
        approve ? "Action Approved" : "Action Denied",
        `${updated.action} on ${updated.target}`,
      );
      void refreshAudit();
      return updated;
    },
    [pushToast, refreshAudit],
  );

  const waitForApprovalDecision = useCallback((approvalId: string): Promise<ApprovalDecision> => {
    return new Promise<ApprovalDecision>((resolve) => {
      const list = approvalWaiters.current.get(approvalId) ?? [];
      list.push(resolve);
      approvalWaiters.current.set(approvalId, list);
      // Ensure pending approvals list is fresh so the TrustedApprovalModal shows immediately
      void kovaApi
        .approvalList(true)
        .then((res) => setPendingApprovals(res.approvals))
        .catch(() => {});
    });
  }, []);

  const subscribePtyOutput = useCallback((sessionId: string, handler: PtyOutputHandler) => {
    let set = ptyOutputListeners.current.get(sessionId);
    if (!set) {
      set = new Set();
      ptyOutputListeners.current.set(sessionId, set);
    }
    set.add(handler);
    return () => {
      const cur = ptyOutputListeners.current.get(sessionId);
      if (cur) {
        cur.delete(handler);
        if (cur.size === 0) ptyOutputListeners.current.delete(sessionId);
      }
    };
  }, []);

  const subscribePtyBlock = useCallback((sessionId: string, handler: PtyBlockHandler) => {
    let set = ptyBlockListeners.current.get(sessionId);
    if (!set) {
      set = new Set();
      ptyBlockListeners.current.set(sessionId, set);
    }
    set.add(handler);
    return () => {
      const cur = ptyBlockListeners.current.get(sessionId);
      if (cur) {
        cur.delete(handler);
        if (cur.size === 0) ptyBlockListeners.current.delete(sessionId);
      }
    };
  }, []);

  const openConnectionModal = useCallback((prefill?: LocalDbCandidate) => {
    setConnectionModalState({ open: true, prefill });
  }, []);

  const closeConnectionModal = useCallback(() => {
    setConnectionModalState({ open: false });
  }, []);

  const previewFileAtLocation = useCallback(
    async (filePath: string, line?: number) => {
      try {
        const ir = await kovaApi.modulePreview(filePath, activeScopeRef.current);
        setQuickPreview({
          title: line ? `${filePath}:${line}` : filePath,
          ir,
          highlightLine: line,
        });
      } catch (err) {
        const msg = err instanceof KovaRpcError ? err.message : String(err);
        pushToast("err", `Preview failed for ${filePath}`, msg);
      }
    },
    [pushToast],
  );

  const clearLogs = useCallback(() => setLogs([]), []);

  const activeWorkspace = useMemo(() => {
    if (activeScope.kind === "global") return null;
    return workspaces.find((w) => w.id === activeScope.projectId) ?? null;
  }, [activeScope, workspaces]);

  const activeWorktree = useMemo(() => {
    if (activeScope.kind !== "worktree") return null;
    return worktrees.find((wt) => wt.id === activeScope.worktreeId) ?? null;
  }, [activeScope, worktrees]);

  const value = useMemo<KovaStoreValue>(
    () => ({
      connectionStatus,
      connectionError,
      daemonStatus,
      lastSeq,
      isSyncing,
      workspaceRevision,
      workspaces,
      worktrees,
      activeScope,
      activeWorkspace,
      activeWorktree,
      setActiveScope,
      openWorkspaceFolder,
      services,
      connections,
      diagnostics,
      checks,
      recentChecks,
      pipelineRuns,
      ptys,
      ptyBlocksBySession,
      artifacts,
      modules,
      mcpTools,
      pendingApprovals,
      logs,
      auditRecords,
      activeTab,
      setActiveTab,
      theme,
      toggleTheme,
      preferredIde,
      setPreferredIde,
      terminalFont,
      setTerminalFont,
      commandPaletteOpen,
      setCommandPaletteOpen,
      bottomDrawerOpen,
      setBottomDrawerOpen,
      bottomDrawerTab,
      setBottomDrawerTab,
      mcpModalOpen,
      setMcpModalOpen,
      modulesModalOpen,
      setModulesModalOpen,
      quitModalOpen,
      setQuitModalOpen,
      connectionModalState,
      openConnectionModal,
      closeConnectionModal,
      quickPreview,
      setQuickPreview,
      previewFileAtLocation,
      syncSnapshot,
      refreshWorktrees,
      refreshAudit,
      reconnectDaemon,
      decideApproval,
      waitForApprovalDecision,
      subscribePtyOutput,
      subscribePtyBlock,
      clearLogs,
      toasts,
      pushToast,
      dismissToast,
    }),
    [
      connectionStatus,
      connectionError,
      daemonStatus,
      lastSeq,
      isSyncing,
      workspaceRevision,
      workspaces,
      worktrees,
      activeScope,
      activeWorkspace,
      activeWorktree,
      setActiveScope,
      openWorkspaceFolder,
      services,
      connections,
      diagnostics,
      checks,
      recentChecks,
      pipelineRuns,
      ptys,
      ptyBlocksBySession,
      artifacts,
      modules,
      mcpTools,
      pendingApprovals,
      logs,
      auditRecords,
      activeTab,
      theme,
      toggleTheme,
      preferredIde,
      setPreferredIde,
      terminalFont,
      setTerminalFont,
      commandPaletteOpen,
      bottomDrawerOpen,
      bottomDrawerTab,
      mcpModalOpen,
      modulesModalOpen,
      quitModalOpen,
      connectionModalState,
      openConnectionModal,
      closeConnectionModal,
      quickPreview,
      previewFileAtLocation,
      syncSnapshot,
      refreshWorktrees,
      refreshAudit,
      reconnectDaemon,
      decideApproval,
      waitForApprovalDecision,
      subscribePtyOutput,
      subscribePtyBlock,
      clearLogs,
      toasts,
      pushToast,
      dismissToast,
    ],
  );

  return <KovaContext.Provider value={value}>{children}</KovaContext.Provider>;
};

export function useKovaStore(): KovaStoreValue {
  const ctx = useContext(KovaContext);
  if (!ctx) {
    throw new Error("useKovaStore must be used inside <KovaProvider>");
  }
  return ctx;
}
