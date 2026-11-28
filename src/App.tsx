import React, { useCallback, useEffect, useRef, useState } from "react";
import { CheckCircle2, XCircle } from "lucide-react";
import * as api from "./api/kova";
import { CloneProjectModal } from "./components/CloneProjectModal";
import { CreateProjectModal } from "./components/CreateProjectModal";
import { McpConnectModal } from "./components/McpConnectModal";
import type {
  DiagnosticsSummary,
  KernelInfo,
  LoadedModule,
  McpStatusResponse,
  ProjectRecord,
  ProjectTemplate,
  ServiceInfo,
  TaskRunRecord,
  WorkspaceContext,
} from "./types/kova";
import { ModulesView } from "./views/ModulesView";
import { WelcomeView } from "./views/WelcomeView";
import { WorkbenchLayoutProvider } from "./workbench/WorkbenchLayoutContext";
import { WorkbenchShell } from "./workbench/WorkbenchShell";

type Toast = { id: number; kind: "ok" | "error"; text: string };
type ScreenMode = "welcome" | "project" | "toolbox" | "welcome-modules";

const AppInner: React.FC = () => {
  const [kernelInfo, setKernelInfo] = useState<KernelInfo | null>(null);
  const [templates, setTemplates] = useState<ProjectTemplate[]>([]);
  const [recentProjects, setRecentProjects] = useState<ProjectRecord[]>([]);
  const [allModules, setAllModules] = useState<LoadedModule[]>([]);
  const [toolboxModules, setToolboxModules] = useState<LoadedModule[]>([]);
  const [workspace, setWorkspace] = useState<WorkspaceContext | null>(null);
  const [screen, setScreen] = useState<ScreenMode>("welcome");

  const [showCreateModal, setShowCreateModal] = useState(false);
  const [showCloneModal, setShowCloneModal] = useState(false);
  const [cloneProgress, setCloneProgress] = useState<string[]>([]);

  const [runs, setRuns] = useState<TaskRunRecord[]>([]);
  const [liveOutputs, setLiveOutputs] = useState<Record<string, string[]>>({});
  const [fsTick, setFsTick] = useState(0);
  const [toast, setToast] = useState<Toast | null>(null);
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [diagnosticsSummary, setDiagnosticsSummary] = useState<DiagnosticsSummary>({
    errorCount: 0,
    warningCount: 0,
    total: 0,
  });
  const [diagnosticsTick, setDiagnosticsTick] = useState(0);
  const [mcpStatus, setMcpStatus] = useState<McpStatusResponse | null>(null);
  const [mcpPulse, setMcpPulse] = useState(false);
  const [showMcpModal, setShowMcpModal] = useState(false);
  const mcpPulseTimerRef = useRef<number | null>(null);

  const activeProjectIdRef = useRef<string | null>(null);
  activeProjectIdRef.current = screen === "project" ? (workspace?.project.id ?? null) : null;

  const toastTimerRef = useRef<number | null>(null);
  const notify = useCallback((kind: "ok" | "error", text: string) => {
    const id = Date.now();
    setToast({ id, kind, text });
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setToast((curr) => (curr?.id === id ? null : curr));
    }, 3600);
  }, []);

  const loadBootstrap = useCallback(async () => {
    try {
      const [info, tpls, recents, mods, tbMods, taskRuns, diagSum, mcpSt] = await Promise.all([
        api.getKernelInfo(),
        api.listTemplates(),
        api.listRecentProjects(),
        api.listModules(),
        api.listToolboxModules(),
        api.listTaskRuns(undefined, 60),
        api.diagnosticsSummary(),
        api.getMcpStatus().catch(() => null),
      ]);
      setKernelInfo(info);
      setTemplates(tpls);
      setRecentProjects(recents);
      setAllModules(mods);
      setToolboxModules(tbMods);
      setRuns(taskRuns);
      setDiagnosticsSummary(diagSum);
      if (mcpSt) setMcpStatus(mcpSt);
    } catch (err) {
      notify("error", api.parseError(err));
    }
  }, [notify]);

  useEffect(() => {
    loadBootstrap();
  }, [loadBootstrap]);

  // Subscribe to real-time kernel events
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    api
      .subscribeKernelEvents((ev) => {
        if (ev.type === "taskStarted") {
          setRuns((prev) => [ev.run, ...prev.filter((r) => r.runId !== ev.run.runId)].slice(0, 100));
          setLiveOutputs((prev) => ({ ...prev, [ev.run.runId]: [] }));
        } else if (ev.type === "taskOutput") {
          setLiveOutputs((prev) => {
            const existing = prev[ev.runId] ?? [];
            const next = [...existing.slice(-240), ev.line];
            return { ...prev, [ev.runId]: next };
          });
          setCloneProgress((prev) => [...prev.slice(-30), ev.line]);
        } else if (ev.type === "taskFinished") {
          setRuns((prev) => [ev.run, ...prev.filter((r) => r.runId !== ev.run.runId)].slice(0, 100));
        } else if (ev.type === "projectFsChanged") {
          if (ev.projectId === activeProjectIdRef.current) {
            setFsTick((t) => t + 1);
          }
        } else if (ev.type === "modulesReloaded") {
          Promise.all([api.listModules(), api.listToolboxModules()])
            .then(([mods, tbMods]) => {
              setAllModules(mods);
              setToolboxModules(tbMods);
            })
            .catch(() => {});
        } else if (ev.type === "serviceStatusChanged") {
          if (ev.projectId === activeProjectIdRef.current) {
            setServices((prev) => {
              const exists = prev.some((s) => s.definition.id === ev.service.definition.id);
              if (exists) {
                return prev.map((s) =>
                  s.definition.id === ev.service.definition.id ? ev.service : s
                );
              }
              return [...prev, ev.service];
            });
          }
        } else if (ev.type === "diagnosticsUpdated") {
          setDiagnosticsTick((t) => t + 1);
          const pid = activeProjectIdRef.current;
          api
            .diagnosticsSummary(pid)
            .then(setDiagnosticsSummary)
            .catch(() => {});
        } else if (ev.type === "mcpActivity") {
          setMcpStatus((prev) =>
            prev
              ? {
                  ...prev,
                  host: {
                    ...prev.host,
                    online: true,
                    totalRequests: ev.totalRequests,
                    activeClients: ev.activeClients,
                    lastMethod: ev.method,
                    lastRequestAt: ev.timestamp,
                  },
                }
              : prev
          );
          setMcpPulse(true);
          if (mcpPulseTimerRef.current) window.clearTimeout(mcpPulseTimerRef.current);
          mcpPulseTimerRef.current = window.setTimeout(() => setMcpPulse(false), 1200);
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});

    return () => {
      unlisten?.();
    };
  }, []);

  const enterWorkspace = useCallback(async (ctx: WorkspaceContext) => {
    setWorkspace(ctx);
    setScreen("project");
    setShowCreateModal(false);
    setShowCloneModal(false);
    try {
      const [recents, taskRuns, svcList, diagSum] = await Promise.all([
        api.listRecentProjects(),
        api.listTaskRuns(ctx.project.id, 60),
        api.serviceList(ctx.project.id).catch(() => [] as ServiceInfo[]),
        api.diagnosticsSummary(ctx.project.id).catch(() => ({ errorCount: 0, warningCount: 0, total: 0 })),
      ]);
      setRecentProjects(recents);
      setRuns(taskRuns);
      setServices(svcList);
      setDiagnosticsSummary(diagSum);
      setDiagnosticsTick((t) => t + 1);
    } catch {
      // ignore
    }
  }, []);

  const enterToolbox = useCallback(async () => {
    setWorkspace(null);
    setServices([]);
    setScreen("toolbox");
    try {
      const [tbMods, taskRuns, diagSum] = await Promise.all([
        api.listToolboxModules(),
        api.listTaskRuns("__global__", 60),
        api.diagnosticsSummary().catch(() => ({ errorCount: 0, warningCount: 0, total: 0 })),
      ]);
      setToolboxModules(tbMods);
      setRuns(taskRuns);
      setDiagnosticsSummary(diagSum);
      setDiagnosticsTick((t) => t + 1);
    } catch {
      // ignore
    }
  }, []);

  const handleOpenProjectPicker = async () => {
    const picked = await api.pickDirectory("打开本地项目目录", kernelInfo?.defaultProjectsDir);
    if (!picked) return;
    try {
      const ctx = await api.openProject(picked);
      await enterWorkspace(ctx);
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleOpenRecent = async (proj: ProjectRecord) => {
    try {
      const ctx = await api.openProjectById(proj.id);
      await enterWorkspace(ctx);
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleSwitchProject = async (projectId: string) => {
    try {
      const ctx = await api.openProjectById(projectId);
      await enterWorkspace(ctx);
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleRemoveRecent = async (projectId: string) => {
    try {
      await api.removeRecentProject(projectId);
      setRecentProjects((prev) => prev.filter((p) => p.id !== projectId));
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleRefreshWorkspace = async () => {
    if (!workspace) return;
    try {
      const ctx = await api.refreshWorkspace(workspace.project.id);
      setWorkspace(ctx);
      setFsTick((t) => t + 1);
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleModulesChanged = async () => {
    const [info, mods, tbMods] = await Promise.all([
      api.getKernelInfo(),
      api.listModules(),
      api.listToolboxModules(),
    ]);
    setKernelInfo(info);
    setAllModules(mods);
    setToolboxModules(tbMods);
    if (workspace) {
      const ctx = await api.refreshWorkspace(workspace.project.id);
      setWorkspace(ctx);
    }
  };

  const handleProjectModuleOverride = async (
    moduleId: string,
    enabled: boolean | null
  ): Promise<WorkspaceContext | null> => {
    if (!workspace) return null;
    try {
      const ctx = await api.setProjectModuleOverride(workspace.project.id, moduleId, enabled);
      setWorkspace(ctx);
      const target = ctx.modules.find((m) => m.manifest.id === moduleId);
      const label = target?.manifest.name ?? moduleId;
      if (enabled === true) {
        notify("ok", `已为当前项目启用「${label}」`);
      } else if (enabled === false) {
        notify("ok", `已从当前项目移除「${label}」`);
      } else {
        notify("ok", `已恢复「${label}」按结构自动匹配`);
      }
      return ctx;
    } catch (err) {
      notify("error", api.parseError(err));
      return null;
    }
  };

  const handleCancelTask = async (runId: string) => {
    try {
      await api.cancelTask(runId);
      notify("ok", "已请求停止任务");
    } catch (err) {
      notify("error", api.parseError(err));
    }
  };

  const handleGoHome = () => {
    setWorkspace(null);
    setScreen("welcome");
    api.listRecentProjects().then(setRecentProjects).catch(() => {});
  };

  return (
    <>
      {screen === "project" && workspace ? (
        <WorkbenchShell
          mode="project"
          workspace={workspace}
          allModules={allModules}
          toolboxModules={toolboxModules}
          recentProjects={recentProjects}
          kernelInfo={kernelInfo}
          runs={runs}
          liveOutputs={liveOutputs}
          fsTick={fsTick}
          services={services}
          onServicesChange={setServices}
          diagnosticsSummary={diagnosticsSummary}
          diagnosticsTick={diagnosticsTick}
          mcpStatus={mcpStatus}
          mcpPulse={mcpPulse}
          onOpenMcpModal={() => setShowMcpModal(true)}
          onGoHome={handleGoHome}
          onEnterToolbox={enterToolbox}
          onSwitchProject={handleSwitchProject}
          onRefreshWorkspace={handleRefreshWorkspace}
          onModulesChanged={handleModulesChanged}
          onProjectModuleOverride={handleProjectModuleOverride}
          onCancelTask={handleCancelTask}
          onNotify={notify}
        />
      ) : screen === "toolbox" ? (
        <WorkbenchShell
          mode="toolbox"
          workspace={null}
          allModules={allModules}
          toolboxModules={toolboxModules}
          recentProjects={recentProjects}
          kernelInfo={kernelInfo}
          runs={runs}
          liveOutputs={liveOutputs}
          fsTick={fsTick}
          services={services}
          onServicesChange={setServices}
          diagnosticsSummary={diagnosticsSummary}
          diagnosticsTick={diagnosticsTick}
          mcpStatus={mcpStatus}
          mcpPulse={mcpPulse}
          onOpenMcpModal={() => setShowMcpModal(true)}
          onGoHome={handleGoHome}
          onEnterToolbox={enterToolbox}
          onSwitchProject={handleSwitchProject}
          onModulesChanged={handleModulesChanged}
          onCancelTask={handleCancelTask}
          onNotify={notify}
        />
      ) : screen === "welcome-modules" ? (
        <ModulesView
          standalone
          modules={allModules}
          kernelInfo={kernelInfo}
          onBack={() => setScreen("welcome")}
          onModulesChanged={handleModulesChanged}
          onNotify={notify}
        />
      ) : (
        <WelcomeView
          recentProjects={recentProjects}
          moduleCount={allModules.length}
          onClickCreate={() => setShowCreateModal(true)}
          onClickOpen={handleOpenProjectPicker}
          onClickClone={() => {
            setCloneProgress([]);
            setShowCloneModal(true);
          }}
          onClickToolbox={enterToolbox}
          onOpenRecent={handleOpenRecent}
          onRemoveRecent={handleRemoveRecent}
          onOpenModules={() => setScreen("welcome-modules")}
          mcpOnline={mcpStatus?.host.online ?? false}
          onOpenMcpModal={() => setShowMcpModal(true)}
        />
      )}

      {showMcpModal && (
        <McpConnectModal
          initialStatus={mcpStatus}
          onStatusUpdated={setMcpStatus}
          onNotify={notify}
          onClose={() => setShowMcpModal(false)}
        />
      )}

      {showCreateModal && (
        <CreateProjectModal
          templates={templates}
          defaultParentDir={kernelInfo?.defaultProjectsDir ?? ""}
          onClose={() => setShowCreateModal(false)}
          onCreated={enterWorkspace}
        />
      )}

      {showCloneModal && (
        <CloneProjectModal
          defaultParentDir={kernelInfo?.defaultProjectsDir ?? ""}
          cloneProgress={cloneProgress}
          onStartClone={() => setCloneProgress([])}
          onClose={() => setShowCloneModal(false)}
          onCloned={enterWorkspace}
        />
      )}

      {toast && (
        <div className={`toast ${toast.kind}`} role="status">
          {toast.kind === "ok" ? (
            <CheckCircle2 size={15} className="text-success" />
          ) : (
            <XCircle size={15} className="text-danger" />
          )}
          <span>{toast.text}</span>
        </div>
      )}
    </>
  );
};

export const App: React.FC = () => (
  <WorkbenchLayoutProvider>
    <AppInner />
  </WorkbenchLayoutProvider>
);
