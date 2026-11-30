import React from "react";
import {
  Activity,
  ChevronLeft,
  ChevronRight,
  Database,
  GitBranch,
  PanelBottom,
  Settings,
  ShieldCheck,
  TerminalSquare,
} from "lucide-react";
import { useI18n } from "../i18n";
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
    preferences,
    updatePreferences,
  } = useKovaStore();
  const { t } = useI18n();

  const collapsed = preferences.navCollapsed;
  const openDiagCount = diagnostics.filter((d) => !d.resolved).length;
  const runningSvcCount = services.filter((s) => s.state === "running").length;
  const runningPtyCount = ptys.filter((p) => p.running).length;
  const enabledModules = modules.filter((m) => m.enabled).length;

  const items: Array<{
    id: WorkspaceTab;
    label: string;
    shortcut: string;
    icon: React.ReactNode;
    badge?: { text: string; tone?: string; errDot?: boolean };
  }> = [
    {
      id: "cockpit",
      label: t("nav.cockpit"),
      shortcut: "⌘1",
      icon: <ShieldCheck size={15} />,
      badge:
        openDiagCount > 0
          ? { text: String(openDiagCount), tone: "badge-err", errDot: true }
          : undefined,
    },
    {
      id: "runtime",
      label: t("nav.runtime"),
      shortcut: "⌘2",
      icon: <Activity size={15} />,
      badge:
        services.length > 0
          ? { text: `${runningSvcCount}/${services.length}`, tone: runningSvcCount > 0 ? "badge-ok" : "" }
          : undefined,
    },
    {
      id: "database",
      label: t("nav.database"),
      shortcut: "⌘3",
      icon: <Database size={15} />,
      badge: connections.length > 0 ? { text: String(connections.length) } : undefined,
    },
    {
      id: "terminal",
      label: t("nav.terminal"),
      shortcut: "⌘4",
      icon: <TerminalSquare size={15} />,
      badge: runningPtyCount > 0 ? { text: String(runningPtyCount), tone: "badge-info" } : undefined,
    },
    {
      id: "git",
      label: t("nav.git"),
      shortcut: "⌘5",
      icon: <GitBranch size={15} />,
    },
  ];

  return (
    <aside
      className={`nav-rail${collapsed ? " collapsed" : ""}`}
      aria-label={t("nav.ariaLabel")}
    >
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
              <span className="nav-item-text">{item.label}</span>
            </span>
            {item.badge ? (
              <>
                <span className={`badge nav-item-meta ${item.badge.tone ?? ""}`}>
                  {item.badge.text}
                </span>
                {collapsed && (
                  <span className={`nav-item-dot${item.badge.errDot ? " err" : ""}`} />
                )}
              </>
            ) : (
              <span
                className="nav-item-meta"
                style={{ fontSize: 10, color: "var(--text-muted)" }}
              >
                {item.shortcut}
              </span>
            )}
          </button>
        ))}
      </nav>

      <div className="nav-group">
        <button
          type="button"
          className="nav-item"
          onClick={() => setModulesModalOpen(true)}
          title={t("nav.settingsTitle")}
        >
          <span className="nav-item-label">
            <Settings size={15} />
            <span className="nav-item-text">{t("nav.settings")}</span>
          </span>
          <span className="badge nav-item-meta">
            {enabledModules}/{modules.length}
          </span>
        </button>

        <button
          type="button"
          className={`nav-item${bottomDrawerOpen ? " active" : ""}`}
          onClick={() => setBottomDrawerOpen(!bottomDrawerOpen)}
          title={t("nav.drawerTitle")}
        >
          <span className="nav-item-label">
            <PanelBottom size={15} />
            <span className="nav-item-text">{t("nav.drawer")}</span>
          </span>
          <span
            className="nav-item-meta"
            style={{ fontSize: 10, color: "var(--text-muted)" }}
          >
            ⌘J
          </span>
        </button>

        <button
          type="button"
          className="nav-item"
          onClick={() => updatePreferences({ navCollapsed: !collapsed })}
          title={collapsed ? t("nav.expandTitle") : t("nav.collapseTitle")}
        >
          <span className="nav-item-label">
            {collapsed ? <ChevronRight size={14} /> : <ChevronLeft size={14} />}
            <span className="nav-item-text">
              {collapsed ? t("nav.expandTitle") : t("nav.collapseTitle")}
            </span>
          </span>
        </button>
      </div>
    </aside>
  );
};
