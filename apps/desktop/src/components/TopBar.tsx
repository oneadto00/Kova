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
  ShieldAlert,
  Sun,
} from "lucide-react";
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
    setQuitModalOpen,
    reconnectDaemon,
    syncSnapshot,
  } = useKovaStore();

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
        ? "Connecting kovad…"
        : "Daemon Offline"
      : failedServices > 0 || openErrors > 0
        ? `${openErrors + failedServices} issue(s)`
        : openWarns > 0
          ? `${openWarns} warning(s)`
          : "Healthy";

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
          aria-label="Active Workspace Scope"
          value={scopeValue}
          onChange={(e) => handleScopeChange(e.target.value)}
        >
          <option value="global">Global (Project-less Mode)</option>
          {workspaces.map((ws) => (
            <React.Fragment key={ws.id}>
              <option value={`project:${ws.id}`}>Project: {ws.name}</option>
              {worktrees
                .filter((wt) => wt.projectId === ws.id)
                .map((wt) => (
                  <option key={wt.id} value={`worktree:${ws.id}:${wt.id}`}>
                    ↳ Worktree: {wt.name} ({wt.branch})
                  </option>
                ))}
            </React.Fragment>
          ))}
        </select>

        <button
          type="button"
          className="btn btn-xs"
          onClick={() => void openWorkspaceFolder()}
          title="Open local project folder"
        >
          <FolderPlus size={12} />
          Open
        </button>

        <button
          type="button"
          className="badge"
          style={{ cursor: "pointer" }}
          onClick={() => (connectionStatus === "connected" ? void syncSnapshot() : void reconnectDaemon())}
          title={
            connectionStatus === "connected"
              ? `kovad v${daemonStatus?.version ?? ""} (PID ${daemonStatus?.pid ?? "?"}) · seq ${lastSeq} · Click to resync`
              : "Click to reconnect to kovad"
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
            Quick actions & jump…
          </span>
          <span className="kbd">⌘K</span>
        </button>
      </div>

      <div className="topbar-right">
        <span className="badge" title="Active managed services">
          <Activity size={11} />
          {runningServices}/{services.length} svc
        </span>

        <span className="badge" title="Registered database / remote connections">
          <Database size={11} />
          {connections.length} db
        </span>

        {pendingApprovals.length > 0 && (
          <span className="badge badge-err" title="Pending trusted approvals">
            <ShieldAlert size={11} />
            {pendingApprovals.length} approval
          </span>
        )}

        <button
          type="button"
          className="btn btn-xs"
          onClick={() => setMcpModalOpen(true)}
          title="Dynamic MCP Server & AI Client Setup"
        >
          <Cpu size={12} style={{ color: "var(--accent)" }} />
          MCP · {6 + mcpTools.length}
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={() => void syncSnapshot()}
          title="Resync state snapshot from kovad"
        >
          <RefreshCw size={13} />
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={toggleTheme}
          title={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
        >
          {theme === "dark" ? <Sun size={14} /> : <Moon size={14} />}
        </button>

        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={() => setQuitModalOpen(true)}
          title="Quit Kova… (inspect active daemon resources)"
        >
          <Power size={14} />
        </button>
      </div>
    </header>
  );
};
