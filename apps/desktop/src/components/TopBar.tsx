import React from "react";
import {
  Activity,
  Command,
  Cpu,
  Database,
  FolderPlus,
  Moon,
  Power,
  RefreshCw,
  Settings,
  ShieldAlert,
  Sun,
} from "lucide-react";
import { useI18n } from "../i18n";
import { useKovaStore } from "../state/store";

export const TopBar: React.FC = () => {
  const {
    connectionStatus,
    daemonStatus,
    lastSeq,
    workspaces,
    worktrees,
    activeScope,
    setActiveScope,
    openWorkspaceFolder,
    services,
    connections,
    diagnostics,
    mcpTools,
    pendingApprovals,
    theme,
    toggleTheme,
    setCommandPaletteOpen,
    setMcpModalOpen,
    setModulesModalOpen,
    requestQuit,
    reconnectDaemon,
    syncSnapshot,
  } = useKovaStore();
  const { t } = useI18n();

  const runningServices = services.filter((s) => s.state === "running").length;
  const failedServices = services.filter((s) => s.state === "failed" || s.health === "failing").length;
  const openErrors = diagnostics.filter((d) => !d.resolved && d.severity === "error").length;
  const openWarns = diagnostics.filter((d) => !d.resolved && d.severity === "warning").length;

  const healthLevel: "ok" | "warn" | "err" =
    connectionStatus !== "connected" || failedServices > 0 || openErrors > 0
      ? "err"
      : openWarns > 0
        ? "warn"
        : "ok";

  const healthLabel =
    connectionStatus !== "connected"
      ? connectionStatus === "reconnecting"
        ? t("topbar.healthConnecting")
        : t("topbar.healthOffline")
      : failedServices > 0 || openErrors > 0
        ? t("topbar.healthIssues", { count: openErrors + failedServices })
        : openWarns > 0
          ? t("topbar.healthWarnings", { count: openWarns })
          : t("topbar.healthOk");

  const scopeValue =
    activeScope.kind === "global"
      ? "global"
      : activeScope.kind === "project"
        ? `project:${activeScope.projectId}`
        : `worktree:${activeScope.projectId}:${activeScope.worktreeId}`;

  const handleScopeChange = (val: string) => {
    if (val === "global") {
      setActiveScope({ kind: "global" });
    } else if (val.startsWith("project:")) {
      setActiveScope({ kind: "project", projectId: val.slice("project:".length) });
    } else if (val.startsWith("worktree:")) {
      const rest = val.slice("worktree:".length);
      const sep = rest.indexOf(":");
      if (sep > 0) {
        setActiveScope({
          kind: "worktree",
          projectId: rest.slice(0, sep),
          worktreeId: rest.slice(sep + 1),
        });
      }
    }
  };

  return (
    <header className="topbar">
      <div className="topbar-left">
        <div className="brand-mark" title={`kovad PID ${daemonStatus?.pid ?? "—"} · seq ${lastSeq}`}>
          <span className="brand-dot" />
          <span>Kova</span>
        </div>

        <select
          className="select select-sm"
          style={{ width: 220 }}
          aria-label={t("topbar.scopeAria")}
          value={scopeValue}
          onChange={(e) => handleScopeChange(e.target.value)}
        >
          <option value="global">{t("topbar.scopeGlobal")}</option>
          {workspaces.map((ws) => (
            <React.Fragment key={ws.id}>
              <option value={`project:${ws.id}`}>
                {t("topbar.scopeProject", { name: ws.name })}
              </option>
              {worktrees
                .filter((wt) => wt.projectId === ws.id)
                .map((wt) => (
                  <option key={wt.id} value={`worktree:${ws.id}:${wt.id}`}>
                    {t("topbar.scopeWorktree", { name: wt.name, branch: wt.branch })}
                  </option>
                ))}
            </React.Fragment>
          ))}
        </select>

        <button
          type="button"
          className="btn btn-xs"
          onClick={() => void openWorkspaceFolder()}
          title={t("topbar.openFolderTitle")}
        >
          <FolderPlus size={12} />
          {t("common.open")}
        </button>

        <button
          type="button"
          className="badge"
          style={{ cursor: "pointer" }}
          onClick={() => (connectionStatus === "connected" ? void syncSnapshot() : void reconnectDaemon())}
          title={
            connectionStatus === "connected"
              ? t("topbar.daemonTooltipConnected", {
                  version: daemonStatus?.version ?? "",
                  pid: daemonStatus?.pid ?? "?",
                  seq: lastSeq,
                })
              : t("topbar.daemonTooltipDisconnected")
          }
        >
          <span className={`status-dot ${healthLevel}`} />
          <span>{healthLabel}</span>
        </button>
      </div>

      <div className="topbar-center">
        <button
          type="button"
          className="btn btn-xs"
          style={{ minWidth: 210, justifyContent: "space-between", color: "var(--text-secondary)" }}
          onClick={() => setCommandPaletteOpen(true)}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <Command size={12} />
            {t("topbar.quickActionsPlaceholder")}
          </span>
          <span className="kbd">⌘K</span>
        </button>
      </div>

      <div className="topbar-right">
        <span className="badge" title={t("topbar.servicesBadgeTitle")}>
          <Activity size={11} />
          {t("topbar.servicesBadge", { running: runningServices, total: services.length })}
        </span>

        <span className="badge" title={t("topbar.connectionsBadgeTitle")}>
          <Database size={11} />
          {t("topbar.connectionsBadge", { count: connections.length })}
        </span>

        {pendingApprovals.length > 0 && (
          <span className="badge badge-err" title={t("topbar.approvalsBadgeTitle")}>
            <ShieldAlert size={11} />
            {t("topbar.approvalsBadge", { count: pendingApprovals.length })}
          </span>
        )}

        <button
          type="button"
          className="btn btn-xs"
          onClick={() => setMcpModalOpen(true)}
          title={t("topbar.mcpTitle")}
        >
          <Cpu size={12} style={{ color: "var(--accent)" }} />
          MCP · {6 + mcpTools.length}
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={() => void syncSnapshot()}
          title={t("topbar.resyncTitle")}
        >
          <RefreshCw size={13} />
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={() => setModulesModalOpen(true)}
          title={t("topbar.settingsTitle")}
        >
          <Settings size={14} />
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={toggleTheme}
          title={theme === "dark" ? t("topbar.switchToLight") : t("topbar.switchToDark")}
        >
          {theme === "dark" ? <Sun size={14} /> : <Moon size={14} />}
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={requestQuit}
          title={t("topbar.quitTitle")}
        >
          <Power size={14} />
        </button>
      </div>
    </header>
  );
};
