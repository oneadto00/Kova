import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  AlertCircle,
  ChevronDown,
  Code2,
  Columns2,
  Eye,
  File,
  Files,
  FileText,
  Folder,
  FolderOpen,
  GitBranch,
  GitCompare,
  Home,
  Info,
  LayoutGrid,
  List,
  Loader2,
  Maximize2,
  Minimize2,
  PanelBottom,
  PanelLeft,
  PanelRight,
  Plug,
  Plus,
  Puzzle,
  RefreshCw,
  Rows2,
  ScrollText,
  Search,
  Server,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import { ActivityPanelContent } from "../components/ActivityDrawer";
import { ModuleIcon } from "../components/ModuleIcon";
import { ProblemsPanel } from "../components/ProblemsPanel";
import { ServiceLogsPanel } from "../components/ServiceLogsPanel";
import { TerminalPanel } from "../components/TerminalPanel";
import type {
  ActionArtifact,
  DiagnosticsSummary,
  ExecutionScope,
  FileEntry,
  HeadingItem,
  KernelInfo,
  LoadedModule,
  McpStatusResponse,
  ModuleCategory,
  ProjectRecord,
  ServiceInfo,
  TaskRunRecord,
  WorkspaceContext,
} from "../types/kova";
import { DeclarativeModuleView } from "../views/DeclarativeModuleView";
import { GitTopologyView } from "../views/GitTopologyView";
import { ModulesView } from "../views/ModulesView";
import { ServicesView } from "../views/ServicesView";
import { UniversalDiffView } from "../views/UniversalDiffView";
import {
  type PreviewMetaSummary,
  UniversalPreviewView,
} from "../views/UniversalPreviewView";
import { FileTree } from "./FileTree";
import { SplitPane } from "./SplitPane";
import {
  type BottomPanelTab,
  type WorkbenchTab,
  useWorkbenchLayout,
} from "./WorkbenchLayoutContext";

type ProjectActivityView =
  | "explorer"
  | "git"
  | "services"
  | "modules-list"
  | "modules-manager";

type ToolboxActivityView =
  | "all"
  | "docs"
  | "software"
  | "preview"
  | "modules-manager";

interface WorkbenchShellProps {
  mode: "project" | "toolbox";
  workspace?: WorkspaceContext | null;
  allModules: LoadedModule[];
  toolboxModules: LoadedModule[];
  recentProjects: ProjectRecord[];
  kernelInfo: KernelInfo | null;
  runs: TaskRunRecord[];
  liveOutputs: Record<string, string[]>;
  fsTick: number;
  services: ServiceInfo[];
  onServicesChange: (next: ServiceInfo[]) => void;
  diagnosticsSummary: DiagnosticsSummary;
  diagnosticsTick: number;
  mcpStatus: McpStatusResponse | null;
  mcpPulse?: boolean;
  onOpenMcpModal: () => void;
  onGoHome: () => void;
  onEnterToolbox: () => void;
  onSwitchProject: (projectId: string) => void;
  onRefreshWorkspace?: () => Promise<void>;
  onModulesChanged: () => Promise<void>;
  onProjectModuleOverride?: (
    moduleId: string,
    enabled: boolean | null
  ) => Promise<WorkspaceContext | null>;
  onCancelTask: (runId: string) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const CATEGORY_META: Record<ModuleCategory, { label: string; order: number }> = {
  "office-docs": { label: "办公文档", order: 1 },
  "dev-docs": { label: "开发文档", order: 2 },
  software: { label: "软件工程", order: 3 },
  hardware: { label: "硬件开发", order: 4 },
  utility: { label: "通用工具", order: 5 },
};

function formatFileSize(bytes: number): string {
  if (bytes === 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatShortPath(path: string): string {
  return path.replace(/^(\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)/, "~");
}

function basename(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || path;
}

export const WorkbenchShell: React.FC<WorkbenchShellProps> = ({
  mode,
  workspace,
  allModules,
  toolboxModules,
  recentProjects,
  kernelInfo,
  runs,
  liveOutputs,
  fsTick,
  services,
  onServicesChange,
  diagnosticsSummary,
  diagnosticsTick,
  mcpStatus,
  mcpPulse,
  onOpenMcpModal,
  onGoHome,
  onEnterToolbox,
  onSwitchProject,
  onRefreshWorkspace,
  onModulesChanged,
  onProjectModuleOverride,
  onCancelTask,
  onNotify,
}) => {
  const {
    layout,
    updateLayout,
    togglePrimarySidebar,
    toggleSecondarySidebar,
    toggleBottomPanel,
    toggleBottomMaximized,
    tabs,
    activeTabId,
    secondaryTabId,
    resetTabs,
    openTab,
    closeTab,
    setActiveTab,
    setSecondaryTab,
    openInSplit,
    toggleSplit,
    closeSplit,
  } = useWorkbenchLayout();

  const [projectView, setProjectView] = useState<ProjectActivityView>("explorer");
  const [toolboxView, setToolboxView] = useState<ToolboxActivityView>("all");
  const [toolboxCwd, setToolboxCwd] = useState<string>(
    () => kernelInfo?.defaultProjectsDir ?? ""
  );
  const [sidebarSearch, setSidebarSearch] = useState("");
  const [showSwitcherMenu, setShowSwitcherMenu] = useState(false);
  const [gitMeta, setGitMeta] = useState<{
    isRepo: boolean;
    changeCount: number;
    branch: string | null;
  } | null>(null);
  const [activeHeadings, setActiveHeadings] = useState<HeadingItem[]>([]);
  const [activePreviewMeta, setActivePreviewMeta] = useState<PreviewMetaSummary | null>(null);
  const [recentOpenedFiles, setRecentOpenedFiles] = useState<string[]>([]);
  const [selectedLogsServiceId, setSelectedLogsServiceId] = useState<string | null>(null);

  // Stage container size observer so inner views always stay layout-aware
  const stageContainerRef = useRef<HTMLDivElement | null>(null);
  const [stageSize, setStageSize] = useState<{ width: number; height: number }>({
    width: 900,
    height: 600,
  });

  useEffect(() => {
    const el = stageContainerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const w = Math.round(entry.contentRect.width);
        const h = Math.round(entry.contentRect.height);
        if (w > 0 && h > 0) setStageSize({ width: w, height: h });
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    if (!toolboxCwd && kernelInfo?.defaultProjectsDir) {
      setToolboxCwd(kernelInfo.defaultProjectsDir);
    }
  }, [kernelInfo?.defaultProjectsDir, toolboxCwd]);

  const projectModules = useMemo(() => {
    if (!workspace) return [];
    return workspace.modules.filter((m) => m.enabled && m.compatible && m.matched);
  }, [workspace]);

  const unmatchedProjectModules = useMemo(() => {
    if (!workspace) return [];
    return workspace.modules.filter((m) => m.enabled && m.compatible && !m.matched);
  }, [workspace]);

  const activeToolboxModules = useMemo(
    () => toolboxModules.filter((m) => m.enabled && m.compatible),
    [toolboxModules]
  );

  const executionScope: ExecutionScope = useMemo(() => {
    if (mode === "project" && workspace) {
      return { kind: "project", projectId: workspace.project.id };
    }
    return { kind: "global", cwd: toolboxCwd || null };
  }, [mode, workspace, toolboxCwd]);

  // Initialize default tabs when switching mode or active project
  const contextKey = mode === "project" ? `project:${workspace?.project.id ?? ""}` : "toolbox";
  const prevContextKeyRef = useRef<string>("");

  useEffect(() => {
    if (prevContextKeyRef.current === contextKey) return;
    prevContextKeyRef.current = contextKey;
    setGitMeta(null);

    if (mode === "project" && workspace) {
      const overviewTab: WorkbenchTab = {
        id: "overview",
        kind: "overview",
        title: "项目概览",
        icon: "layers",
        closable: true,
      };
      const gitMod = workspace.modules.find(
        (m) => m.manifest.id === "kova-git" && m.enabled && m.compatible && m.matched
      );
      if (gitMod) {
        const gitTab: WorkbenchTab = {
          id: "module:kova-git",
          kind: "module",
          title: "Git 拓扑",
          icon: "git-branch",
          moduleId: "kova-git",
          closable: true,
        };
        resetTabs([gitTab, overviewTab], gitTab.id);
      } else {
        resetTabs([overviewTab], overviewTab.id);
      }
    } else if (mode === "toolbox") {
      const homeTab: WorkbenchTab = {
        id: "toolbox-home",
        kind: "toolbox-home",
        title: "工具箱首页",
        icon: "wrench",
        closable: false,
      };
      const devUtils = activeToolboxModules.find((m) => m.manifest.id === "kova-dev-utils");
      if (devUtils) {
        const utilsTab: WorkbenchTab = {
          id: `module:${devUtils.manifest.id}`,
          kind: "module",
          title: devUtils.manifest.name,
          icon: devUtils.manifest.icon,
          moduleId: devUtils.manifest.id,
          closable: true,
        };
        resetTabs([homeTab, utilsTab], utilsTab.id);
      } else {
        resetTabs([homeTab], homeTab.id);
      }
    }
  }, [contextKey, mode, workspace, activeToolboxModules, resetTabs]);

  const openModuleTab = useCallback(
    (mod: LoadedModule, split = false) => {
      const tab: WorkbenchTab = {
        id: `module:${mod.manifest.id}`,
        kind: "module",
        title: mod.manifest.name.replace(" 拓扑与版本控制", ""),
        icon: mod.manifest.icon,
        moduleId: mod.manifest.id,
        closable: true,
      };
      if (split) {
        openInSplit(tab, "horizontal");
      } else {
        openTab(tab, "primary");
      }
    },
    [openInSplit, openTab]
  );

  /** Open a file (project-relative or absolute) in a read-only preview tab (supports highlightLine for M3). */
  const openFilePreviewTab = useCallback(
    (filePath: string, title?: string, split = false, highlightLine?: number | null) => {
      const tab: WorkbenchTab = {
        id: `file:${filePath}`,
        kind: "file-preview",
        title: title || basename(filePath),
        icon: "file-text",
        filePath,
        highlightLine: highlightLine ?? null,
        closable: true,
      };
      setRecentOpenedFiles((prev) => [filePath, ...prev.filter((p) => p !== filePath)].slice(0, 12));
      if (split) {
        openInSplit(tab, "horizontal");
      } else {
        openTab(tab, "primary");
      }
    },
    [openInSplit, openTab]
  );

  /** Open a universal read-only Diff tab (Git document/code revision diff or two local files). */
  const openGitDiffTab = useCallback(
    (relPath: string, baseRev = "HEAD", targetRev = "__WORKING__", split = false) => {
      const tab: WorkbenchTab = {
        id: `diff:git:${relPath}:${baseRev}:${targetRev}`,
        kind: "file-diff",
        title: `对比: ${basename(relPath)}`,
        icon: "git-branch",
        diffConfig: {
          mode: "git",
          relPath,
          baseRev,
          targetRev,
        },
        closable: true,
      };
      if (split) {
        openInSplit(tab, "horizontal");
      } else {
        openTab(tab, "primary");
      }
    },
    [openInSplit, openTab]
  );

  const openLocalFilesDiffTab = useCallback(
    (leftPath = "", rightPath = "") => {
      const tab: WorkbenchTab = {
        id: `diff:local:${leftPath || "new"}:${rightPath || "new"}`,
        kind: "file-diff",
        title:
          leftPath && rightPath
            ? `对比: ${basename(leftPath)} vs ${basename(rightPath)}`
            : "本地双文件对比",
        icon: "file-text",
        diffConfig: {
          mode: "files",
          leftPath,
          rightPath,
        },
        closable: true,
      };
      openTab(tab, "primary");
    },
    [openTab]
  );

  const handlePreviewArtifact = useCallback(
    (artifact: ActionArtifact) => {
      if (artifact.kind === "dir") {
        api.openInFileManager(artifact.path).catch((e) => onNotify("error", api.parseError(e)));
        return;
      }
      openFilePreviewTab(artifact.path, artifact.label || basename(artifact.path));
    },
    [openFilePreviewTab, onNotify]
  );

  const openModulesManagerTab = useCallback(() => {
    openTab(
      {
        id: "modules-manager",
        kind: "modules-manager",
        title: "模块管理",
        icon: "puzzle",
        closable: true,
      },
      "primary"
    );
  }, [openTab]);

  const openServicesTab = useCallback(
    (split = false) => {
      const tab: WorkbenchTab = {
        id: "services-view",
        kind: "services",
        title: "服务与端口",
        icon: "server",
        closable: true,
      };
      if (split) openInSplit(tab, "horizontal");
      else openTab(tab, "primary");
    },
    [openInSplit, openTab]
  );

  const handleEnableModuleForProject = useCallback(
    async (mod: LoadedModule, openAfter = false) => {
      if (!onProjectModuleOverride) return;
      const updated = await onProjectModuleOverride(mod.manifest.id, true);
      if (updated && openAfter) {
        const nextMod = updated.modules.find((m) => m.manifest.id === mod.manifest.id) ?? mod;
        openModuleTab(nextMod);
      }
    },
    [onProjectModuleOverride, openModuleTab]
  );

  const handleDisableModuleForProject = useCallback(
    async (mod: LoadedModule) => {
      if (!onProjectModuleOverride) return;
      await onProjectModuleOverride(mod.manifest.id, false);
      closeTab(`module:${mod.manifest.id}`);
    },
    [onProjectModuleOverride, closeTab]
  );

  /** Shared jump-to-file handler for Terminal clickable links, Problems panel, and Service logs. */
  const handleJumpToFile = useCallback(
    (rawPath: string, line?: number) => {
      let target = rawPath.trim().replace(/^\.[\\/]/, "");
      if (mode === "project" && workspace) {
        const rootNorm = workspace.project.rootPath.replace(/[\\/]+$/, "");
        if (target.startsWith(rootNorm + "/") || target.startsWith(rootNorm + "\\")) {
          target = target.slice(rootNorm.length + 1);
        }
      }
      openFilePreviewTab(target, basename(target), false, line ?? null);
    },
    [mode, workspace, openFilePreviewTab]
  );

  const handleProjectActivityClick = (view: ProjectActivityView) => {
    if (view === "modules-manager") {
      openModulesManagerTab();
      return;
    }
    if (view === "git") {
      const gitMod = projectModules.find((m) => m.manifest.id === "kova-git");
      if (gitMod) openModuleTab(gitMod);
    } else if (view === "services") {
      openServicesTab();
    }
    if (projectView === view && layout.primarySidebarOpen) {
      togglePrimarySidebar();
    } else {
      setProjectView(view);
      if (!layout.primarySidebarOpen) updateLayout({ primarySidebarOpen: true });
    }
  };

  const handleToolboxActivityClick = (view: ToolboxActivityView) => {
    if (view === "modules-manager") {
      openModulesManagerTab();
      return;
    }
    if (toolboxView === view && layout.primarySidebarOpen) {
      togglePrimarySidebar();
    } else {
      setToolboxView(view);
      if (!layout.primarySidebarOpen) updateLayout({ primarySidebarOpen: true });
    }
  };

  const currentRootPath =
    mode === "project" && workspace ? workspace.project.rootPath : toolboxCwd || kernelInfo?.defaultProjectsDir || "";

  const activeTab = useMemo(
    () => tabs.find((t) => t.id === activeTabId) ?? tabs[0] ?? null,
    [tabs, activeTabId]
  );
  const secondaryTab = useMemo(
    () => tabs.find((t) => t.id === secondaryTabId) ?? null,
    [tabs, secondaryTabId]
  );

  const findModuleById = useCallback(
    (moduleId?: string): LoadedModule | undefined => {
      if (!moduleId) return undefined;
      if (mode === "project" && workspace) {
        return workspace.modules.find((m) => m.manifest.id === moduleId);
      }
      return (
        toolboxModules.find((m) => m.manifest.id === moduleId) ??
        allModules.find((m) => m.manifest.id === moduleId)
      );
    },
    [mode, workspace, toolboxModules, allModules]
  );

  const filteredToolboxModules = useMemo(() => {
    const q = sidebarSearch.trim().toLowerCase();
    return activeToolboxModules.filter((m) => {
      if (toolboxView === "docs") {
        if (m.manifest.category !== "office-docs" && m.manifest.category !== "dev-docs") {
          return false;
        }
      } else if (toolboxView === "software") {
        if (m.manifest.category !== "software" && m.manifest.category !== "utility") {
          return false;
        }
      }
      if (!q) return true;
      return (
        m.manifest.name.toLowerCase().includes(q) ||
        m.manifest.description.toLowerCase().includes(q) ||
        m.manifest.id.toLowerCase().includes(q)
      );
    });
  }, [activeToolboxModules, toolboxView, sidebarSearch]);

  const groupedToolboxModules = useMemo(() => {
    const map = new Map<ModuleCategory, LoadedModule[]>();
    for (const mod of filteredToolboxModules) {
      const cat = mod.manifest.category || "utility";
      const list = map.get(cat) ?? [];
      list.push(mod);
      map.set(cat, list);
    }
    return Array.from(map.entries()).sort(
      (a, b) => (CATEGORY_META[a[0]]?.order ?? 99) - (CATEGORY_META[b[0]]?.order ?? 99)
    );
  }, [filteredToolboxModules]);

  const runningRuns = useMemo(() => runs.filter((r) => r.status === "running"), [runs]);

  const renderTabContent = (tab: WorkbenchTab | null) => {
    if (!tab) {
      return (
        <div className="stage-empty-state">
          <LayoutGrid size={28} className="text-muted" />
          <div className="stage-empty-title">无打开的标签页</div>
          <p className="text-muted">从左侧栏选择文件或模块工具以在此打开</p>
          {mode === "project" ? (
            <button
              className="btn-secondary btn-sm"
              onClick={() =>
                openTab({ id: "overview", kind: "overview", title: "项目概览", icon: "layers", closable: true })
              }
            >
              打开项目概览
            </button>
          ) : (
            <button
              className="btn-secondary btn-sm"
              onClick={() =>
                openTab({
                  id: "toolbox-home",
                  kind: "toolbox-home",
                  title: "工具箱首页",
                  icon: "wrench",
                  closable: false,
                })
              }
            >
              打开工具箱首页
            </button>
          )}
        </div>
      );
    }

    if (tab.kind === "overview" && workspace) {
      return (
        <div className="page-scroll">
          <div className="page-header">
            <div>
              <h2>{workspace.project.name}</h2>
              <p className="mono text-muted" style={{ fontSize: 12 }}>
                {workspace.project.rootPath}
              </p>
            </div>
            {projectModules.some((m) => m.manifest.id === "kova-git") && (
              <div className="btn-group">
                <button
                  className="btn-primary btn-sm"
                  onClick={() => {
                    const gm = projectModules.find((m) => m.manifest.id === "kova-git");
                    if (gm) openModuleTab(gm);
                  }}
                >
                  <GitBranch size={14} /> 打开 Git 拓扑
                </button>
              </div>
            )}
          </div>

          <section className="action-section">
            <div className="section-label">
              按项目结构已启用模块 ({projectModules.length})
            </div>
            {projectModules.length === 0 ? (
              <div className="card-surface empty-hint">
                当前目录结构暂未自动匹配到模块，可在下方手动为本项目启用或前往「模块管理」安装
              </div>
            ) : (
              <div className="overview-modules-row">
                {projectModules.map((mod) => (
                  <div
                    key={mod.manifest.id}
                    className="overview-mod-card overview-mod-card-rich"
                    onClick={() => openModuleTab(mod)}
                    role="button"
                    tabIndex={0}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        openModuleTab(mod);
                      }
                    }}
                  >
                    <div className="overview-mod-head">
                      <div className="btn-group" style={{ minWidth: 0 }}>
                        <ModuleIcon
                          name={mod.manifest.icon}
                          ui={mod.manifest.ui}
                          size={15}
                          className="text-accent"
                        />
                        <strong className="truncate">{mod.manifest.name}</strong>
                      </div>
                      {onProjectModuleOverride && (
                        <button
                          type="button"
                          className="icon-btn xs"
                          title="从当前项目移除该模块"
                          onClick={(e) => {
                            e.stopPropagation();
                            handleDisableModuleForProject(mod);
                          }}
                        >
                          <X size={12} />
                        </button>
                      )}
                    </div>
                    <span className="text-muted" style={{ fontSize: 12 }}>
                      {mod.manifest.description}
                    </span>
                    {mod.matchReason && (
                      <div className="mod-match-reason">
                        <span className="pill-code">{mod.matchReason}</span>
                      </div>
                    )}
                  </div>
                ))}
              </div>
            )}

            {unmatchedProjectModules.length > 0 && onProjectModuleOverride && (
              <div className="unmatched-mods-box">
                <div className="unmatched-mods-title">
                  未命中当前项目结构的已安装模块 ({unmatchedProjectModules.length}) · 可按需手动启用
                </div>
                <div className="unmatched-mods-chips">
                  {unmatchedProjectModules.map((mod) => (
                    <button
                      key={mod.manifest.id}
                      type="button"
                      className="unmatched-mod-chip"
                      title={mod.manifest.description}
                      onClick={() => handleEnableModuleForProject(mod, true)}
                    >
                      <ModuleIcon
                        name={mod.manifest.icon}
                        ui={mod.manifest.ui}
                        size={13}
                        className="text-muted"
                      />
                      <span>{mod.manifest.name.replace(" 拓扑与版本控制", "")}</span>
                      <Plus size={12} className="text-accent" />
                    </button>
                  ))}
                </div>
              </div>
            )}
          </section>

          <section className="action-section">
            <div className="section-label">
              顶层目录内容 ({workspace.overview.totalTopEntries} 项 · 只读)
            </div>
            <div className="card-surface file-list-card">
              {workspace.overview.entries.length === 0 ? (
                <div className="empty-hint">空目录</div>
              ) : (
                workspace.overview.entries.map((entry) => (
                  <div
                    key={entry.relativePath}
                    className={`file-list-row ${entry.isDir ? "" : "clickable"}`}
                    onClick={() => {
                      if (!entry.isDir) {
                        openFilePreviewTab(entry.relativePath, entry.name);
                      }
                    }}
                  >
                    {entry.isDir ? (
                      <Folder size={14} className="text-accent" />
                    ) : (
                      <File size={14} className="text-muted" />
                    )}
                    <span className="mono flex-1 truncate">{entry.name}</span>
                    <span className="text-muted mono" style={{ fontSize: 11 }}>
                      {entry.isDir ? "目录" : formatFileSize(entry.size)}
                    </span>
                  </div>
                ))
              )}
            </div>
          </section>
        </div>
      );
    }

    if (tab.kind === "toolbox-home") {
      return (
        <div className="page-scroll">
          <div className="page-header">
            <div>
              <div className="btn-group" style={{ marginBottom: 4 }}>
                <Wrench size={18} className="text-accent" />
                <h2 style={{ margin: 0 }}>独立工具箱</h2>
              </div>
              <p className="text-muted">
                无需创建或打开项目，直接运行通用开发工具、格式转换与文档对比分析。
              </p>
            </div>
            <div className="btn-group">
              <button
                className="btn-secondary btn-sm"
                onClick={async () => {
                  const picked = await api.pickDirectory("选择工具箱默认工作目录", toolboxCwd || undefined);
                  if (picked) {
                    setToolboxCwd(picked);
                    onNotify("ok", `已切换工作目录至 ${formatShortPath(picked)}`);
                  }
                }}
              >
                <FolderOpen size={13} /> 工作目录：{formatShortPath(toolboxCwd || "~")}
              </button>
            </div>
          </div>

          <section className="action-section">
            <div className="section-label">可用工具模块 ({activeToolboxModules.length})</div>
            {activeToolboxModules.length === 0 ? (
              <div className="card-surface empty-hint">
                暂无支持独立工具箱模式的已启用模块，可前往「模块管理」启用或安装。
              </div>
            ) : (
              <div className="overview-modules-row">
                {activeToolboxModules.map((mod) => (
                  <button
                    key={mod.manifest.id}
                    className="overview-mod-card"
                    onClick={() => openModuleTab(mod)}
                  >
                    <div className="btn-group">
                      <ModuleIcon
                        name={mod.manifest.icon}
                        ui={mod.manifest.ui}
                        size={16}
                        className="text-accent"
                      />
                      <strong>{mod.manifest.name}</strong>
                      <span className="pill-code" style={{ marginLeft: "auto" }}>
                        {CATEGORY_META[mod.manifest.category]?.label ?? mod.manifest.category}
                      </span>
                    </div>
                    <span className="text-muted" style={{ fontSize: 12 }}>
                      {mod.manifest.description}
                    </span>
                  </button>
                ))}
              </div>
            )}
          </section>

          <section className="action-section">
            <div className="section-label">快捷只读预览与文档对比</div>
            <div className="overview-modules-row">
              <button
                className="overview-mod-card"
                onClick={async () => {
                  const picked = await api.pickFile("选择要只读预览的任意文件");
                  if (picked) openFilePreviewTab(picked, basename(picked));
                }}
              >
                <div className="btn-group">
                  <Eye size={16} className="text-accent" />
                  <strong>全域只读文件预览</strong>
                </div>
                <span className="text-muted" style={{ fontSize: 12 }}>
                  支持代码、HTML 沙盒、Markdown、Word/Excel/PPT/PDF、图片、SQLite 与压缩包。
                </span>
              </button>
              <button
                className="overview-mod-card"
                onClick={() => openLocalFilesDiffTab("", "")}
              >
                <div className="btn-group">
                  <GitCompare size={16} className="text-accent" />
                  <strong>本地双文件直接对比 (Diff)</strong>
                </div>
                <span className="text-muted" style={{ fontSize: 12 }}>
                  无需 Git 仓库，直接对比两版 Word (.docx)、Excel、JSON/YAML/CSV 或源代码差异。
                </span>
              </button>
            </div>
          </section>
        </div>
      );
    }

    if (tab.kind === "modules-manager") {
      return (
        <ModulesView
          modules={mode === "project" && workspace ? workspace.modules : allModules}
          kernelInfo={kernelInfo}
          onModulesChanged={onModulesChanged}
          onNotify={onNotify}
        />
      );
    }

    if (tab.kind === "services" && mode === "project" && workspace) {
      return (
        <ServicesView
          key={`services:${workspace.project.id}`}
          projectId={workspace.project.id}
          projectName={workspace.project.name}
          services={services}
          onServicesChange={onServicesChange}
          onOpenLogsPanel={(sid) => {
            setSelectedLogsServiceId(sid);
            toggleBottomPanel("logs");
          }}
          onJumpToFile={handleJumpToFile}
          onNotify={onNotify}
        />
      );
    }

    if (tab.kind === "file-preview" && tab.filePath) {
      const isPrimaryActive = tab.id === activeTab?.id;
      return (
        <UniversalPreviewView
          key={`${contextKey}:${tab.filePath}`}
          scope={executionScope}
          filePath={tab.filePath}
          projectRoot={mode === "project" ? workspace?.project.rootPath : null}
          fsTick={fsTick}
          highlightLine={tab.highlightLine}
          onHeadingsChange={isPrimaryActive ? setActiveHeadings : undefined}
          onMetaChange={isPrimaryActive ? setActivePreviewMeta : undefined}
          onOpenDiffWithHead={
            mode === "project" && workspace?.overview.hasGit
              ? (fp) => openGitDiffTab(fp, "HEAD", "__WORKING__")
              : undefined
          }
          onOpenInSplit={(fp) => openFilePreviewTab(fp, basename(fp), true)}
          onPreviewFile={(fp, title) => openFilePreviewTab(fp, title)}
          onNotify={onNotify}
        />
      );
    }

    if (tab.kind === "file-diff" && tab.diffConfig) {
      const cfg = tab.diffConfig;
      return (
        <UniversalDiffView
          key={tab.id}
          mode={cfg.mode}
          projectId={mode === "project" ? workspace?.project.id : null}
          relPath={cfg.relPath}
          baseRev={cfg.baseRev}
          targetRev={cfg.targetRev}
          leftPath={cfg.leftPath}
          rightPath={cfg.rightPath}
          fsTick={fsTick}
          onNotify={onNotify}
        />
      );
    }

    if (tab.kind === "module") {
      const mod = findModuleById(tab.moduleId);
      if (!mod) {
        return (
          <div className="stage-empty-state">
            <Puzzle size={26} className="text-muted" />
            <div className="stage-empty-title">模块已卸载或不可用</div>
            <button className="btn-secondary btn-sm" onClick={() => closeTab(tab.id)}>
              关闭此标签页
            </button>
          </div>
        );
      }

      if (mod.manifest.ui === "git" && mode === "project" && workspace) {
        return (
          <GitTopologyView
            key={workspace.project.id}
            projectId={workspace.project.id}
            projectName={workspace.project.name}
            fsTick={fsTick}
            onNotify={onNotify}
            onTopologyMeta={setGitMeta}
            onOpenFullDiff={(relPath, baseRev, targetRev) =>
              openGitDiffTab(relPath, baseRev, targetRev)
            }
            onOpenPreview={(relPath) => openFilePreviewTab(relPath, basename(relPath))}
          />
        );
      }

      return (
        <DeclarativeModuleView
          key={`${contextKey}-${mod.manifest.id}`}
          scope={executionScope}
          module={mod}
          runs={runs}
          liveOutputs={liveOutputs}
          onPreviewArtifact={handlePreviewArtifact}
          onNotify={onNotify}
        />
      );
    }

    return null;
  };

  const renderPrimarySidebarContent = () => {
    if (mode === "project" && workspace) {
      if (projectView === "explorer") {
        return (
          <div className="wb-sidebar-pane">
            <div className="wb-sidebar-header">
              <span>资源管理器</span>
              <button
                className="btn-ghost btn-xs"
                onClick={() =>
                  openTab({
                    id: "overview",
                    kind: "overview",
                    title: "项目概览",
                    icon: "layers",
                    closable: true,
                  })
                }
              >
                概览
              </button>
            </div>
            <FileTree
              projectId={workspace.project.id}
              fsTick={fsTick}
              selectedPath={activeTab?.kind === "file-preview" ? activeTab.filePath : null}
              onSelectFile={(entry: FileEntry) =>
                openFilePreviewTab(entry.relativePath, entry.name)
              }
              onNotify={onNotify}
            />
          </div>
        );
      }

      if (projectView === "git") {
        const gitMod = projectModules.find((m) => m.manifest.id === "kova-git");
        const installedGitMod = workspace.modules.find(
          (m) => m.manifest.id === "kova-git" && m.enabled && m.compatible
        );
        return (
          <div className="wb-sidebar-pane">
            <div className="wb-sidebar-header">
              <span>GIT 版本控制</span>
            </div>
            <div className="wb-sidebar-body">
              <div className="sidebar-info-card">
                <div className="btn-group" style={{ marginBottom: 6 }}>
                  <GitBranch size={14} className="text-accent" />
                  <strong>{gitMeta?.branch || (workspace.overview.hasGit ? "Git 仓库" : "未初始化")}</strong>
                </div>
                <p className="text-muted" style={{ fontSize: 12, margin: "0 0 10px" }}>
                  {gitMod
                    ? gitMeta
                      ? gitMeta.isRepo
                        ? `工作区待处理变更：${gitMeta.changeCount} 项`
                        : "当前项目尚未初始化 Git 仓库"
                      : "打开主区 Git 拓扑标签以查看完整提交图与命令面板。"
                    : "当前目录未检测到 .git 仓库结构，已按结构特征自动隐藏 Git 模块。"}
                </p>
                {gitMod ? (
                  <div className="btn-group">
                    <button className="btn-primary btn-xs" onClick={() => openModuleTab(gitMod)}>
                      打开拓扑
                    </button>
                    <button
                      className="btn-secondary btn-xs"
                      onClick={() => openModuleTab(gitMod, true)}
                    >
                      分屏打开
                    </button>
                  </div>
                ) : (
                  installedGitMod &&
                  onProjectModuleOverride && (
                    <button
                      className="btn-primary btn-xs"
                      onClick={() => handleEnableModuleForProject(installedGitMod, true)}
                    >
                      <Plus size={12} /> 为本项目启用 Git 并初始化
                    </button>
                  )
                )}
              </div>
            </div>
          </div>
        );
      }

      if (projectView === "modules-list") {
        return (
          <div className="wb-sidebar-pane">
            <div className="wb-sidebar-header">
              <span>已启用模块 ({projectModules.length})</span>
              <button className="btn-ghost btn-xs" onClick={openModulesManagerTab}>
                管理
              </button>
            </div>
            <div className="wb-sidebar-body">
              {projectModules.length === 0 ? (
                <div className="sidebar-empty-hint">
                  当前项目结构未命中任何模块，可在下方按需手动启用
                </div>
              ) : (
                projectModules.map((mod) => {
                  const isAct = activeTab?.moduleId === mod.manifest.id;
                  return (
                    <div
                      key={mod.manifest.id}
                      className={`wb-list-item ${isAct ? "active" : ""}`}
                      title={mod.matchReason || mod.manifest.description}
                    >
                      <button
                        className="wb-list-item-main"
                        onClick={() => openModuleTab(mod)}
                      >
                        <ModuleIcon name={mod.manifest.icon} ui={mod.manifest.ui} size={14} />
                        <span className="truncate flex-1">
                          {mod.manifest.name.replace(" 拓扑与版本控制", "")}
                        </span>
                      </button>
                      <button
                        className="icon-btn xs wb-list-split-btn"
                        title="在右侧分屏打开"
                        onClick={() => openModuleTab(mod, true)}
                      >
                        <Columns2 size={12} />
                      </button>
                      {onProjectModuleOverride && (
                        <button
                          className="icon-btn xs wb-list-split-btn"
                          title="从当前项目移除"
                          onClick={() => handleDisableModuleForProject(mod)}
                        >
                          <X size={11} />
                        </button>
                      )}
                    </div>
                  );
                })
              )}

              {unmatchedProjectModules.length > 0 && onProjectModuleOverride && (
                <div className="wb-sidebar-group" style={{ marginTop: 14 }}>
                  <div className="wb-sidebar-group-title">
                    未命中当前结构 ({unmatchedProjectModules.length})
                  </div>
                  {unmatchedProjectModules.map((mod) => (
                    <div key={mod.manifest.id} className="wb-list-item is-unmatched">
                      <button
                        className="wb-list-item-main"
                        title={`点击为当前项目启用「${mod.manifest.name}」`}
                        onClick={() => handleEnableModuleForProject(mod, true)}
                      >
                        <ModuleIcon name={mod.manifest.icon} ui={mod.manifest.ui} size={14} />
                        <span className="truncate flex-1">
                          {mod.manifest.name.replace(" 拓扑与版本控制", "")}
                        </span>
                        <Plus size={12} className="text-accent" />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        );
      }

      if (projectView === "services") {
        const runningSvcs = services.filter(
          (s) => s.status === "running" || s.status === "starting"
        );
        return (
          <div className="wb-sidebar-pane">
            <div className="wb-sidebar-header">
              <span>服务与日志 ({services.length})</span>
              <button className="btn-ghost btn-xs" onClick={() => openServicesTab()}>
                打开面板
              </button>
            </div>
            <div className="wb-sidebar-body">
              <div className="sidebar-info-card" style={{ marginBottom: 10 }}>
                <div className="btn-group" style={{ marginBottom: 6 }}>
                  <Server size={14} className="text-accent" />
                  <strong>项目服务托管</strong>
                  <span className="pill-code mono" style={{ marginLeft: "auto" }}>
                    {runningSvcs.length}/{services.length}
                  </span>
                </div>
                <p className="text-muted" style={{ fontSize: 12, margin: "0 0 8px" }}>
                  自动发现前后端、数据库与 Docker Compose 服务，支持依赖拓扑启停与端口守卫。
                </p>
                <div className="btn-group">
                  <button className="btn-primary btn-xs" onClick={() => openServicesTab()}>
                    服务面板
                  </button>
                  <button className="btn-secondary btn-xs" onClick={() => openServicesTab(true)}>
                    分屏打开
                  </button>
                </div>
              </div>

              {services.map((s) => (
                <div key={s.definition.id} className="wb-list-item">
                  <button
                    className="wb-list-item-main"
                    onClick={() => openServicesTab()}
                  >
                    <span className={`svc-health-lamp health-${s.health} status-${s.status}`} />
                    <span className="truncate flex-1">{s.definition.name}</span>
                    <span className="text-muted mono" style={{ fontSize: 10.5 }}>
                      {s.status}
                    </span>
                  </button>
                </div>
              ))}
            </div>
          </div>
        );
      }
    }

    // Toolbox mode sidebar views
    if (toolboxView === "preview") {
      return (
        <div className="wb-sidebar-pane">
          <div className="wb-sidebar-header">
            <span>临时预览与对比</span>
          </div>
          <div className="wb-sidebar-body">
            <div className="sidebar-info-card">
              <div className="btn-group" style={{ marginBottom: 6 }}>
                <Eye size={14} className="text-accent" />
                <strong>全域只读预览 & 对比</strong>
              </div>
              <p className="text-muted" style={{ fontSize: 12, margin: "0 0 10px" }}>
                打开电脑上任意文件只读检视（代码、HTML 沙盒、DOCX/XLSX/PDF、图片、SQLite/ZIP），或直接对两个本地文档做 Diff。
              </p>
              <div className="stack-sm">
                <button
                  className="btn-primary btn-xs"
                  onClick={async () => {
                    const picked = await api.pickFile("选择要只读预览的文件");
                    if (picked) openFilePreviewTab(picked, basename(picked));
                  }}
                >
                  <FileText size={12} /> 选择本地文件预览
                </button>
                <button
                  className="btn-secondary btn-xs"
                  onClick={() => openLocalFilesDiffTab("", "")}
                >
                  <GitCompare size={12} /> 对比两个本地文件 (Diff)
                </button>
              </div>
            </div>

            {recentOpenedFiles.length > 0 && (
              <div className="wb-sidebar-group" style={{ marginTop: 12 }}>
                <div className="wb-sidebar-group-title">本次已打开 ({recentOpenedFiles.length})</div>
                {recentOpenedFiles.map((fp) => (
                  <div key={fp} className="wb-list-item">
                    <button
                      className="wb-list-item-main"
                      title={fp}
                      onClick={() => openFilePreviewTab(fp, basename(fp))}
                    >
                      <FileText size={13} className="text-muted" />
                      <span className="truncate flex-1">{basename(fp)}</span>
                    </button>
                    <button
                      className="icon-btn xs wb-list-split-btn"
                      title="在右侧分屏打开"
                      onClick={() => openFilePreviewTab(fp, basename(fp), true)}
                    >
                      <Columns2 size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      );
    }

    const viewTitles: Record<ToolboxActivityView, string> = {
      all: "全部工具",
      docs: "文档转换与转译",
      software: "软件工程工具",
      preview: "临时预览区",
      "modules-manager": "模块管理",
    };

    return (
      <div className="wb-sidebar-pane">
        <div className="wb-sidebar-header">
          <span>{viewTitles[toolboxView]}</span>
          <button
            className="btn-ghost btn-xs"
            onClick={() =>
              openTab({
                id: "toolbox-home",
                kind: "toolbox-home",
                title: "工具箱首页",
                icon: "wrench",
                closable: false,
              })
            }
          >
            首页
          </button>
        </div>

        <div className="sidebar-toolbar">
          <div className="sidebar-search">
            <Search size={12} className="text-muted" />
            <input
              type="text"
              value={sidebarSearch}
              onChange={(e) => setSidebarSearch(e.target.value)}
              placeholder="搜索工具模块..."
            />
            {sidebarSearch && (
              <button className="icon-btn xs" onClick={() => setSidebarSearch("")}>
                <X size={11} />
              </button>
            )}
          </div>
        </div>

        <div className="wb-sidebar-body">
          {groupedToolboxModules.length === 0 ? (
            <div className="sidebar-info-card">
              <p className="text-muted" style={{ fontSize: 12, margin: 0 }}>
                当前分类下暂无匹配工具模块。
              </p>
            </div>
          ) : (
            groupedToolboxModules.map(([cat, list]) => (
              <div key={cat} className="wb-sidebar-group">
                <div className="wb-sidebar-group-title">
                  {CATEGORY_META[cat]?.label ?? cat} ({list.length})
                </div>
                {list.map((mod) => {
                  const isAct = activeTab?.moduleId === mod.manifest.id;
                  return (
                    <div key={mod.manifest.id} className={`wb-list-item ${isAct ? "active" : ""}`}>
                      <button
                        className="wb-list-item-main"
                        onClick={() => openModuleTab(mod)}
                      >
                        <ModuleIcon name={mod.manifest.icon} ui={mod.manifest.ui} size={14} />
                        <span className="truncate flex-1">{mod.manifest.name}</span>
                      </button>
                      <button
                        className="icon-btn xs wb-list-split-btn"
                        title="在右侧分屏打开"
                        onClick={() => openModuleTab(mod, true)}
                      >
                        <Columns2 size={12} />
                      </button>
                    </div>
                  );
                })}
              </div>
            ))
          )}
        </div>
      </div>
    );
  };

  const renderSecondarySidebar = () => {
    const activeMod = activeTab?.kind === "module" ? findModuleById(activeTab.moduleId) : undefined;
    return (
      <aside className="wb-secondary-sidebar">
        <div className="wb-sidebar-header">
          <div className="btn-group">
            <Info size={13} className="text-accent" />
            <span>上下文辅助栏</span>
          </div>
          <button
            className="icon-btn xs"
            onClick={toggleSecondarySidebar}
            title="收起辅助侧栏 (⌘⌥B)"
          >
            <X size={13} />
          </button>
        </div>

        <div className="wb-sidebar-body">
          <div className="inspector-section">
            <div className="inspector-label">当前工作区</div>
            <div className="inspector-kv">
              <span>运行模式</span>
              <strong>{mode === "project" ? "项目工作台" : "独立工具箱"}</strong>
            </div>
            <div className="inspector-kv">
              <span>活动标签</span>
              <span className="truncate">{activeTab?.title || "-"}</span>
            </div>
            <div className="inspector-kv">
              <span>主区尺寸</span>
              <span className="mono">
                {stageSize.width} × {stageSize.height}
              </span>
            </div>
            {kernelInfo && (
              <div className="inspector-kv">
                <span>操作系统</span>
                <span className="mono">
                  {kernelInfo.os} ({kernelInfo.arch})
                </span>
              </div>
            )}
          </div>

          {activeMod && (
            <div className="inspector-section">
              <div className="inspector-label">模块元信息</div>
              <div className="inspector-kv">
                <span>ID</span>
                <span className="mono">{activeMod.manifest.id}</span>
              </div>
              <div className="inspector-kv">
                <span>版本</span>
                <span className="mono">v{activeMod.manifest.version}</span>
              </div>
              <div className="inspector-kv">
                <span>作用域</span>
                <span>{activeMod.manifest.scope}</span>
              </div>
              <div className="inspector-kv">
                <span>动作数量</span>
                <span className="mono">{activeMod.manifest.actions.length}</span>
              </div>
              {activeMod.manifest.id === "kova-git" && gitMeta && (
                <div className="inspector-kv">
                  <span>当前分支</span>
                  <span className="mono">{gitMeta.branch || "未初始化"}</span>
                </div>
              )}
            </div>
          )}

          {activeTab?.kind === "file-preview" && activeTab.filePath && (
            <>
              <div className="inspector-section">
                <div className="inspector-label">文件元信息（只读）</div>
                <div className="inspector-kv">
                  <span>文件</span>
                  <span className="mono truncate" title={activePreviewMeta?.fullPath || activeTab.filePath}>
                    {activePreviewMeta?.fileName || basename(activeTab.filePath)}
                  </span>
                </div>
                {activePreviewMeta && (
                  <>
                    <div className="inspector-kv">
                      <span>类型</span>
                      <span className="pill-code mono">{activePreviewMeta.formatLabel}</span>
                    </div>
                    <div className="inspector-kv">
                      <span>体积</span>
                      <span className="mono">{formatFileSize(activePreviewMeta.byteSize) || "0 B"}</span>
                    </div>
                    <div className="inspector-kv">
                      <span>MIME</span>
                      <span className="mono truncate">{activePreviewMeta.mime}</span>
                    </div>
                  </>
                )}
              </div>

              {activeHeadings.length > 0 && (
                <div className="inspector-section">
                  <div className="inspector-label">
                    <List size={11} style={{ marginRight: 4, verticalAlign: -1 }} />
                    文档大纲 TOC ({activeHeadings.length})
                  </div>
                  <div className="toc-list">
                    {activeHeadings.map((h, idx) => (
                      <button
                        key={`${h.anchor}-${idx}`}
                        className="toc-item truncate"
                        style={{ paddingLeft: `${6 + (Math.max(1, h.level) - 1) * 12}px` }}
                        title={h.text}
                        onClick={() => {
                          const el = document.getElementById(h.anchor);
                          el?.scrollIntoView({ behavior: "smooth", block: "start" });
                        }}
                      >
                        {h.text}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </>
          )}

          <div className="inspector-section">
            <div className="inspector-label">布局快捷键</div>
            <div className="inspector-kv">
              <span>主侧栏折叠</span>
              <span className="pill-code mono">⌘/Ctrl + B</span>
            </div>
            <div className="inspector-kv">
              <span>辅助侧栏</span>
              <span className="pill-code mono">⌘/Ctrl + Alt + B</span>
            </div>
            <div className="inspector-kv">
              <span>底部面板</span>
              <span className="pill-code mono">⌘/Ctrl + J</span>
            </div>
          </div>
        </div>
      </aside>
    );
  };

  const renderBottomPanel = () => {
    const runningServiceCount = services.filter(
      (s) => s.status === "running" || s.status === "starting"
    ).length;
    const bottomTabs: Array<{ id: BottomPanelTab; label: string; icon: React.ReactNode; badge?: number }> = [
      { id: "terminal", label: "终端", icon: <Terminal size={12} /> },
      {
        id: "problems",
        label: "问题与报错",
        icon: <AlertCircle size={12} />,
        badge: diagnosticsSummary.total,
      },
      {
        id: "logs",
        label: "服务日志",
        icon: <ScrollText size={12} />,
        badge: runningServiceCount > 0 ? runningServiceCount : undefined,
      },
      { id: "activity", label: "执行记录", icon: <Activity size={12} />, badge: runs.length },
    ];

    return (
      <section className="wb-bottom-panel">
        <div className="wb-bottom-header">
          <div className="wb-bottom-tabs">
            {bottomTabs.map((t) => (
              <button
                key={t.id}
                className={`wb-bottom-tab ${layout.activeBottomTab === t.id ? "active" : ""}`}
                onClick={() => updateLayout({ activeBottomTab: t.id })}
              >
                {t.icon}
                <span>{t.label}</span>
                {typeof t.badge === "number" && (
                  <span
                    className={`wb-tab-count mono ${t.id === "problems" && diagnosticsSummary.errorCount > 0 ? "has-err" : ""}`}
                  >
                    {t.badge}
                  </span>
                )}
              </button>
            ))}
          </div>

          <div className="btn-group">
            <button
              className="icon-btn xs"
              onClick={toggleBottomMaximized}
              title={layout.bottomPanelMaximized ? "还原面板高度" : "最大化底部面板"}
            >
              {layout.bottomPanelMaximized ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
            </button>
            <button
              className="icon-btn xs"
              onClick={() => toggleBottomPanel()}
              title="收起底部面板 (⌘J)"
            >
              <X size={13} />
            </button>
          </div>
        </div>

        <div className="wb-bottom-body">
          {/* Keep TerminalPanel mounted so persistent xterm WebGL canvas & scrollback survive tab switches */}
          <div
            style={{
              display: layout.activeBottomTab === "terminal" ? "flex" : "none",
              flex: 1,
              minHeight: 0,
              width: "100%",
              height: "100%",
            }}
          >
            <TerminalPanel
              visible={layout.bottomPanelOpen && layout.activeBottomTab === "terminal"}
              projectId={mode === "project" ? workspace?.project.id ?? null : null}
              cwd={currentRootPath}
              onJumpToFile={handleJumpToFile}
              onNotify={onNotify}
            />
          </div>

          {layout.activeBottomTab === "activity" && (
            <ActivityPanelContent
              runs={runs}
              liveOutputs={liveOutputs}
              onCancel={onCancelTask}
            />
          )}

          {layout.activeBottomTab === "problems" && (
            <ProblemsPanel
              projectId={mode === "project" ? workspace?.project.id ?? null : null}
              projectRoot={mode === "project" ? workspace?.project.rootPath ?? null : null}
              diagnosticsTick={diagnosticsTick}
              onJumpToFile={handleJumpToFile}
              onNotify={onNotify}
            />
          )}

          {layout.activeBottomTab === "logs" && (
            <ServiceLogsPanel
              projectId={mode === "project" ? workspace?.project.id ?? null : null}
              services={services}
              initialServiceId={selectedLogsServiceId}
              onJumpToFile={handleJumpToFile}
            />
          )}
        </div>
      </section>
    );
  };

  const renderMainStage = () => {
    const isSplit = layout.splitOrientation !== "none";
    const splitDir = layout.splitOrientation === "vertical" ? "vertical" : "horizontal";

    const primaryPane = (
      <div className="wb-editor-group">
        <div className="wb-tabbar">
          <div className="wb-tabs-scroll">
            {tabs.map((tab) => {
              const isActive = tab.id === activeTab?.id;
              return (
                <div
                  key={tab.id}
                  className={`wb-tab ${isActive ? "active" : ""}`}
                  onClick={() => setActiveTab(tab.id)}
                  role="tab"
                  aria-selected={isActive}
                >
                  <ModuleIcon name={tab.icon} size={13} />
                  <span className="wb-tab-title truncate">{tab.title}</span>
                  {tab.closable !== false && (
                    <button
                      className="wb-tab-close"
                      title="关闭标签"
                      onClick={(e) => {
                        e.stopPropagation();
                        closeTab(tab.id);
                      }}
                    >
                      <X size={11} />
                    </button>
                  )}
                </div>
              );
            })}
          </div>

          <div className="wb-tabbar-actions">
            {activeTab && (
              <button
                className={`icon-btn xs ${layout.splitOrientation === "horizontal" ? "active-toggle" : ""}`}
                onClick={() => toggleSplit("horizontal")}
                title="左右分屏对比"
              >
                <Columns2 size={13} />
              </button>
            )}
            {activeTab && (
              <button
                className={`icon-btn xs ${layout.splitOrientation === "vertical" ? "active-toggle" : ""}`}
                onClick={() => toggleSplit("vertical")}
                title="上下分屏对比"
              >
                <Rows2 size={13} />
              </button>
            )}
          </div>
        </div>

        <div className="wb-pane-content">{renderTabContent(activeTab)}</div>
      </div>
    );

    const secondaryPane = isSplit ? (
      <div className="wb-editor-group secondary-group">
        <div className="wb-tabbar">
          <div className="wb-tabs-scroll">
            {tabs.map((tab) => {
              const isSec = tab.id === secondaryTab?.id;
              return (
                <button
                  key={`sec-${tab.id}`}
                  className={`wb-tab ${isSec ? "active" : ""}`}
                  onClick={() => setSecondaryTab(tab.id)}
                >
                  <ModuleIcon name={tab.icon} size={13} />
                  <span className="wb-tab-title truncate">{tab.title}</span>
                </button>
              );
            })}
          </div>
          <div className="wb-tabbar-actions">
            <button className="icon-btn xs" onClick={closeSplit} title="关闭分屏">
              <X size={13} />
            </button>
          </div>
        </div>

        <div className="wb-pane-content">
          {renderTabContent(secondaryTab ?? activeTab)}
        </div>
      </div>
    ) : null;

    return (
      <div ref={stageContainerRef} className="wb-main-stage">
        {isSplit ? (
          <SplitPane
            direction={splitDir}
            mode="ratio"
            size={layout.splitRatio}
            defaultSize={0.5}
            minSize={0.2}
            maxSize={0.8}
            onSizeChange={(ratio) => updateLayout({ splitRatio: ratio })}
            first={primaryPane}
            second={secondaryPane}
          />
        ) : (
          primaryPane
        )}
      </div>
    );
  };

  const isMac = kernelInfo?.os === "macos";

  return (
    <div className="wb-root">
      {/* Compact Window Titlebar */}
      <header className={`wb-topbar ${isMac ? "is-macos" : ""}`} data-tauri-drag-region>
        <div className="topbar-left">
          <button className="icon-btn" onClick={onGoHome} title="返回首页">
            <Home size={15} />
          </button>

          <div className="project-switcher-wrap">
            <button
              className="project-switcher-btn"
              onClick={() => setShowSwitcherMenu((v) => !v)}
            >
              {mode === "toolbox" && <Wrench size={14} className="text-accent" />}
              <span className="project-switcher-name">
                {mode === "project" && workspace ? workspace.project.name : "独立工具箱"}
              </span>
              {mode === "project" && gitMeta?.branch && (
                <span className="topbar-branch mono">{gitMeta.branch}</span>
              )}
              <ChevronDown size={13} className="text-muted" />
            </button>

            {showSwitcherMenu && (
              <div
                className="dropdown-menu"
                onMouseLeave={() => setShowSwitcherMenu(false)}
              >
                <div className="dropdown-label">模式与项目切换</div>
                <button
                  className={`dropdown-item ${mode === "toolbox" ? "active" : ""}`}
                  onClick={() => {
                    setShowSwitcherMenu(false);
                    if (mode !== "toolbox") onEnterToolbox();
                  }}
                >
                  <Wrench size={13} style={{ marginRight: 6 }} />
                  <span>独立工具箱（无项目模式）</span>
                </button>
                {recentProjects.length > 0 && <div className="dropdown-sep" />}
                {recentProjects.map((p) => (
                  <button
                    key={p.id}
                    className={`dropdown-item ${mode === "project" && p.id === workspace?.project.id ? "active" : ""}`}
                    onClick={() => {
                      setShowSwitcherMenu(false);
                      if (mode !== "project" || p.id !== workspace?.project.id) {
                        onSwitchProject(p.id);
                      }
                    }}
                  >
                    <span className="truncate">{p.name}</span>
                  </button>
                ))}
                <div className="dropdown-sep" />
                <button
                  className="dropdown-item"
                  onClick={() => {
                    setShowSwitcherMenu(false);
                    onGoHome();
                  }}
                >
                  创建 / 打开 / 克隆其他项目...
                </button>
              </div>
            )}
          </div>
        </div>

        <div className="topbar-right">
          <div className="wb-layout-toggles">
            <button
              className={`icon-btn xs ${layout.primarySidebarOpen ? "active-toggle" : ""}`}
              onClick={togglePrimarySidebar}
              title="切换主侧栏 (⌘/Ctrl+B)"
            >
              <PanelLeft size={14} />
            </button>
            <button
              className={`icon-btn xs ${layout.bottomPanelOpen ? "active-toggle" : ""}`}
              onClick={() => toggleBottomPanel()}
              title="切换底部面板 (⌘/Ctrl+J)"
            >
              <PanelBottom size={14} />
            </button>
            <button
              className={`icon-btn xs ${layout.secondarySidebarOpen ? "active-toggle" : ""}`}
              onClick={toggleSecondarySidebar}
              title="切换辅助侧栏 (⌘/Ctrl+Alt+B)"
            >
              <PanelRight size={14} />
            </button>
          </div>

          <div className="topbar-divider" />

          {currentRootPath && (
            <>
              <button
                className="btn-ghost btn-xs"
                onClick={() =>
                  api
                    .openInFileManager(currentRootPath)
                    .catch((e) => onNotify("error", api.parseError(e)))
                }
                title="在文件管理器中打开"
              >
                <FolderOpen size={13} /> 文件管理器
              </button>
              <button
                className="btn-ghost btn-xs"
                onClick={() =>
                  api
                    .openInExternalTerminal(currentRootPath)
                    .catch((e) => onNotify("error", api.parseError(e)))
                }
                title="在系统终端打开"
              >
                <Terminal size={13} /> 外部终端
              </button>
            </>
          )}
          <button
            className="icon-btn"
            onClick={() => {
              if (mode === "project" && onRefreshWorkspace) {
                onRefreshWorkspace();
              } else {
                onModulesChanged();
              }
            }}
            title="刷新"
          >
            <RefreshCw size={14} />
          </button>
        </div>
      </header>

      {/* Main 6-Area Body: ActivityBar + Resizable PrimarySidebar / Center (MainStage + BottomPanel) / SecondarySidebar */}
      <div className="wb-body">
        {/* 1. Activity Bar (46px fixed) */}
        <nav className="wb-activity-bar" aria-label="活动栏">
          <div className="wb-activity-top">
            {mode === "project" ? (
              <>
                <button
                  className={`wb-activity-btn ${projectView === "explorer" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleProjectActivityClick("explorer")}
                  title="资源管理器"
                >
                  <Files size={19} strokeWidth={1.75} />
                </button>
                <button
                  className={`wb-activity-btn ${projectView === "git" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleProjectActivityClick("git")}
                  title="Git 拓扑与版本控制"
                >
                  <GitBranch size={19} strokeWidth={1.75} />
                  {gitMeta && gitMeta.isRepo && gitMeta.changeCount > 0 && (
                    <span className="wb-activity-badge">{gitMeta.changeCount}</span>
                  )}
                </button>
                <button
                  className={`wb-activity-btn ${projectView === "services" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleProjectActivityClick("services")}
                  title="服务与日志"
                >
                  <Server size={19} strokeWidth={1.75} />
                  {services.some((s) => s.status === "running" || s.status === "starting") && (
                    <span className="wb-activity-badge">
                      {services.filter((s) => s.status === "running" || s.status === "starting").length}
                    </span>
                  )}
                </button>
                <button
                  className={`wb-activity-btn ${projectView === "modules-list" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleProjectActivityClick("modules-list")}
                  title="模块工具"
                >
                  <Wrench size={19} strokeWidth={1.75} />
                </button>
              </>
            ) : (
              <>
                <button
                  className={`wb-activity-btn ${toolboxView === "all" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleToolboxActivityClick("all")}
                  title="全部工具"
                >
                  <LayoutGrid size={19} strokeWidth={1.75} />
                </button>
                <button
                  className={`wb-activity-btn ${toolboxView === "docs" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleToolboxActivityClick("docs")}
                  title="文档转换与转译"
                >
                  <FileText size={19} strokeWidth={1.75} />
                </button>
                <button
                  className={`wb-activity-btn ${toolboxView === "software" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleToolboxActivityClick("software")}
                  title="软件工程工具"
                >
                  <Code2 size={19} strokeWidth={1.75} />
                </button>
                <button
                  className={`wb-activity-btn ${toolboxView === "preview" && layout.primarySidebarOpen ? "active" : ""}`}
                  onClick={() => handleToolboxActivityClick("preview")}
                  title="临时预览区"
                >
                  <Eye size={19} strokeWidth={1.75} />
                </button>
              </>
            )}
          </div>

          <div className="wb-activity-bottom">
            <button
              className={`wb-activity-btn ${activeTab?.kind === "modules-manager" ? "active" : ""}`}
              onClick={openModulesManagerTab}
              title="模块管理"
            >
              <Puzzle size={19} strokeWidth={1.75} />
            </button>
          </div>
        </nav>

        {/* 2 + 3 + 4 + 5: Nested Resizable SplitPanes */}
        <div className="wb-dock-area">
          <SplitPane
            direction="horizontal"
            mode="first-px"
            size={layout.primarySidebarWidth}
            defaultSize={250}
            minSize={180}
            maxSize={460}
            firstHidden={!layout.primarySidebarOpen}
            onSizeChange={(w) => updateLayout({ primarySidebarWidth: w })}
            first={<aside className="wb-primary-sidebar">{renderPrimarySidebarContent()}</aside>}
            second={
              <SplitPane
                direction="horizontal"
                mode="second-px"
                size={layout.secondarySidebarWidth}
                defaultSize={300}
                minSize={220}
                maxSize={500}
                secondHidden={!layout.secondarySidebarOpen}
                onSizeChange={(w) => updateLayout({ secondarySidebarWidth: w })}
                first={
                  <SplitPane
                    direction="vertical"
                    mode="second-px"
                    size={layout.bottomPanelHeight}
                    defaultSize={240}
                    minSize={140}
                    maxSize={760}
                    maxFraction={0.75}
                    firstHidden={layout.bottomPanelOpen && layout.bottomPanelMaximized}
                    secondHidden={!layout.bottomPanelOpen}
                    onSizeChange={(h) => updateLayout({ bottomPanelHeight: h })}
                    first={renderMainStage()}
                    second={renderBottomPanel()}
                  />
                }
                second={renderSecondarySidebar()}
              />
            }
          />
        </div>
      </div>

      {/* 6. Status Bar (24px fixed bottom bar) */}
      <footer className="wb-statusbar">
        <div className="wb-status-left">
          <span className={`wb-status-mode ${mode}`}>
            {mode === "project" ? workspace?.project.name : "独立工具箱"}
          </span>

          {mode === "project" && gitMeta?.branch && (
            <button
              className="wb-status-item mono"
              onClick={() => {
                const gm = projectModules.find((m) => m.manifest.id === "kova-git");
                if (gm) openModuleTab(gm);
              }}
              title="打开 Git 拓扑"
            >
              <GitBranch size={11} />
              <span>{gitMeta.branch}</span>
              {gitMeta.changeCount > 0 && <span>*{gitMeta.changeCount}</span>}
            </button>
          )}

          <button
            className={`wb-status-item ${diagnosticsSummary.errorCount > 0 ? "has-error" : diagnosticsSummary.warningCount > 0 ? "has-warn" : ""}`}
            onClick={() => toggleBottomPanel("problems")}
            title={`错误 ${diagnosticsSummary.errorCount} · 警告 ${diagnosticsSummary.warningCount}（点击打开问题面板）`}
          >
            <AlertCircle size={11} />
            <span className="mono">
              {diagnosticsSummary.errorCount}
              {diagnosticsSummary.warningCount > 0 ? ` / ${diagnosticsSummary.warningCount}⚠` : ""}
            </span>
          </button>

          <button
            className="wb-status-item"
            onClick={() => toggleBottomPanel("terminal")}
            title="打开内置终端 (⌘/Ctrl+J)"
          >
            <Terminal size={11} />
            <span>终端</span>
          </button>

          <button
            className="wb-status-item"
            onClick={() => toggleBottomPanel("activity")}
            title="打开执行记录面板 (⌘/Ctrl+J)"
          >
            {runningRuns.length > 0 ? (
              <>
                <Loader2 size={11} className="spin" />
                <span>正在执行：{runningRuns[0].title}</span>
              </>
            ) : (
              <>
                <Activity size={11} />
                <span>执行记录 ({runs.length})</span>
              </>
            )}
          </button>
        </div>

        <div className="wb-status-right">
          {mode === "project" && services.length > 0 && (() => {
            const running = services.filter((s) => s.status === "running" || s.status === "starting");
            const failed = services.some((s) => s.status === "failed" || s.health === "failing");
            const starting = services.some((s) => s.status === "starting");
            const lamp = failed ? "red" : starting ? "yellow" : running.length > 0 ? "green" : "gray";
            return (
              <button
                className="wb-status-item"
                onClick={() => openServicesTab()}
                title="查看项目托管服务与健康状态"
              >
                <span className={`wb-status-lamp lamp-${lamp}`} />
                <Server size={11} />
                <span className="mono">
                  服务 {running.length}/{services.length}
                </span>
              </button>
            );
          })()}

          <button
            className={`wb-status-item wb-status-mcp ${mcpStatus?.host.online ? "is-online" : "is-offline"} ${mcpPulse ? "is-pulsing" : ""}`}
            onClick={onOpenMcpModal}
            title={
              mcpStatus?.host.online
                ? `MCP 共享宿主就绪 (${mcpStatus.host.endpoint}) · 累计 ${mcpStatus.host.totalRequests} 次请求（点击配置 AI Agent 接入）`
                : "点击配置 AI Agent / MCP 接入（离线时自动走无头模式）"
            }
          >
            <span
              className={`wb-status-lamp ${mcpStatus?.host.online ? "lamp-green" : "lamp-yellow"}`}
            />
            <Plug size={11} />
            <span className="mono">
              {mcpStatus?.host.online ? "MCP 就绪" : "MCP 离线"}
              {mcpStatus && mcpStatus.host.totalRequests > 0
                ? ` · ${mcpStatus.host.totalRequests}`
                : ""}
            </span>
          </button>

          {kernelInfo && (
            <span className="wb-status-item mono" title="当前运行平台">
              {kernelInfo.os} · {kernelInfo.arch}
            </span>
          )}
          <span className="wb-status-item mono">
            v{kernelInfo?.version ?? "0.2.0"}
          </span>
        </div>
      </footer>
    </div>
  );
};
