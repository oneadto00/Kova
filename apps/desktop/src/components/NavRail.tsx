import React from "react";
import {
  Activity,
  Blocks,
  Database,
  GitBranch,
  PanelBottom,
  ShieldCheck,
  TerminalSquare,
} from "lucide-react";
import { useKovaStore, type WorkspaceTab } from "../state/store";

export const NavRail: React.FC = () => {
  const {
    activeTab,
    setActiveTab,
    diagnostics,
    services,
    connections,
    ptys,
    modules,
    bottomDrawerOpen,
    setBottomDrawerOpen,
    setModulesModalOpen,
  } = useKovaStore();

  const openDiagCount = diagnostics.filter((d) => !d.resolved).length;
  const runningSvcCount = services.filter((s) => s.state === "running").length;
  const runningPtyCount = ptys.filter((p) => p.running).length;
  const enabledModules = modules.filter((m) => m.enabled).length;

  const items: Array<{
    id: WorkspaceTab;
    label: string;
    shortcut: string;
    icon: React.ReactNode;
    badge?: { text: string; tone?: string };
  }> = [
    {
      id: "cockpit",
      label: "Cockpit",
      shortcut: "⌘1",
      icon: <ShieldCheck size={15} />,
      badge:
        openDiagCount > 0
          ? { text: String(openDiagCount), tone: "badge-err" }
          : undefined,
    },
    {
      id: "runtime",
      label: "Runtime",
      shortcut: "⌘2",
      icon: <Activity size={15} />,
      badge:
        services.length > 0
          ? { text: `${runningSvcCount}/${services.length}`, tone: runningSvcCount > 0 ? "badge-ok" : "" }
          : undefined,
    },
    {
      id: "database",
      label: "Database",
      shortcut: "⌘3",
      icon: <Database size={15} />,
      badge: connections.length > 0 ? { text: String(connections.length) } : undefined,
    },
    {
      id: "terminal",
      label: "Terminals",
      shortcut: "⌘4",
      icon: <TerminalSquare size={15} />,
      badge: runningPtyCount > 0 ? { text: String(runningPtyCount), tone: "badge-info" } : undefined,
    },
    {
      id: "git",
      label: "Git & Inspect",
      shortcut: "⌘5",
      icon: <GitBranch size={15} />,
    },
  ];

  return (
    <aside className="nav-rail" aria-label="Workspaces">
      <nav className="nav-group">
        {items.map((item) => (
          <button
            key={item.id}
            type="button"
            className={`nav-item${activeTab === item.id ? " active" : ""}`}
            onClick={() => setActiveTab(item.id)}
            title={`${item.label} (${item.shortcut})`}
          >
            <span className="nav-item-label">
              {item.icon}
              <span>{item.label}</span>
            </span>
            {item.badge ? (
              <span className={`badge ${item.badge.tone ?? ""}`}>{item.badge.text}</span>
            ) : (
              <span style={{ fontSize: 10, color: "var(--text-muted)" }}>{item.shortcut}</span>
            )}
          </button>
        ))}
      </nav>

      <div className="nav-group">
        <button
          type="button"
          className="nav-item"
          onClick={() => setModulesModalOpen(true)}
          title="Manage L1/L2/L3 modules, Vault keys & IDE/font preferences"
        >
          <span className="nav-item-label">
            <Blocks size={15} />
            <span>Modules & Prefs</span>
          </span>
          <span className="badge">
            {enabledModules}/{modules.length}
          </span>
        </button>

        <button
          type="button"
          className={`nav-item${bottomDrawerOpen ? " active" : ""}`}
          onClick={() => setBottomDrawerOpen(!bottomDrawerOpen)}
          title="Toggle Logs / Audit / Activity Drawer (⌘J)"
        >
          <span className="nav-item-label">
            <PanelBottom size={15} />
            <span>Console Drawer</span>
          </span>
          <span style={{ fontSize: 10, color: "var(--text-muted)" }}>⌘J</span>
        </button>
      </div>
    </aside>
  );
};
