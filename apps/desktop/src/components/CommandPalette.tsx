import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Blocks,
  Cpu,
  Database,
  FolderPlus,
  GitBranch,
  Moon,
  PanelBottom,
  Power,
  Search,
  ShieldCheck,
  TerminalSquare,
} from "lucide-react";
import { useKovaStore } from "../state/store";

interface PaletteItem {
  id: string;
  group: string;
  label: string;
  hint?: string;
  icon: React.ReactNode;
  run: () => void;
}

export const CommandPalette: React.FC = () => {
  const {
    commandPaletteOpen,
    setCommandPaletteOpen,
    setActiveTab,
    openWorkspaceFolder,
    openConnectionModal,
    setMcpModalOpen,
    setModulesModalOpen,
    setQuitModalOpen,
    bottomDrawerOpen,
    setBottomDrawerOpen,
    toggleTheme,
    syncSnapshot,
    workspaces,
    setActiveScope,
    connections,
    services,
  } = useKovaStore();

  const [query, setQuery] = useState("");
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (commandPaletteOpen) {
      setQuery("");
      setSelectedIdx(0);
      window.setTimeout(() => inputRef.current?.focus(), 20);
    }
  }, [commandPaletteOpen]);

  const items = useMemo<PaletteItem[]>(() => {
    const closeAnd = (fn: () => void) => () => {
      setCommandPaletteOpen(false);
      fn();
    };

    const list: PaletteItem[] = [
      {
        id: "nav-cockpit",
        group: "Workspaces",
        label: "Go to Cockpit (Overview & R1/R2/R3 Diagnostics)",
        hint: "⌘1",
        icon: <ShieldCheck size={14} />,
        run: closeAnd(() => setActiveTab("cockpit")),
      },
      {
        id: "nav-runtime",
        group: "Workspaces",
        label: "Go to Runtime (Service DAG, Logs, Jobs & Checks)",
        hint: "⌘2",
        icon: <Activity size={14} />,
        run: closeAnd(() => setActiveTab("runtime")),
      },
      {
        id: "nav-database",
        group: "Workspaces",
        label: "Go to Database (DBeaver-lite Console)",
        hint: "⌘3",
        icon: <Database size={14} />,
        run: closeAnd(() => setActiveTab("database")),
      },
      {
        id: "nav-terminal",
        group: "Workspaces",
        label: "Go to Terminals (OMZ / Powerlevel10k Persistent PTY)",
        hint: "⌘4",
        icon: <TerminalSquare size={14} />,
        run: closeAnd(() => setActiveTab("terminal")),
      },
      {
        id: "nav-git",
        group: "Workspaces",
        label: "Go to Git & Inspect (Worktrees, Diff & Docs Preview)",
        hint: "⌘5",
        icon: <GitBranch size={14} />,
        run: closeAnd(() => setActiveTab("git")),
      },
      {
        id: "act-open-ws",
        group: "Actions",
        label: "Open Local Project Workspace…",
        icon: <FolderPlus size={14} />,
        run: closeAnd(() => void openWorkspaceFolder()),
      },
      {
        id: "act-new-conn",
        group: "Actions",
        label: "New Database Connection (MySQL / PostgreSQL / SQLite / Redis)…",
        icon: <Database size={14} />,
        run: closeAnd(() => {
          setActiveTab("database");
          openConnectionModal();
        }),
      },
      {
        id: "act-mcp",
        group: "Actions",
        label: "Connect AI Client via MCP (Claude Code / Codex / Cursor / Antigravity)",
        icon: <Cpu size={14} />,
        run: closeAnd(() => setMcpModalOpen(true)),
      },
      {
        id: "act-modules",
        group: "Actions",
        label: "Manage Modules, Vault Secrets & Preferences",
        icon: <Blocks size={14} />,
        run: closeAnd(() => setModulesModalOpen(true)),
      },
      {
        id: "act-drawer",
        group: "View",
        label: bottomDrawerOpen ? "Hide Bottom Logs & Audit Drawer" : "Show Bottom Logs & Audit Drawer",
        hint: "⌘J",
        icon: <PanelBottom size={14} />,
        run: closeAnd(() => setBottomDrawerOpen(!bottomDrawerOpen)),
      },
      {
        id: "act-theme",
        group: "View",
        label: "Toggle Dark / Light Theme",
        icon: <Moon size={14} />,
        run: closeAnd(toggleTheme),
      },
      {
        id: "act-resync",
        group: "Daemon",
        label: "Resync Full Snapshot from kovad",
        icon: <Activity size={14} />,
        run: closeAnd(() => void syncSnapshot()),
      },
      {
        id: "act-quit",
        group: "Daemon",
        label: "Quit Kova & Inspect Active Daemon Resources…",
        hint: "⌘Q",
        icon: <Power size={14} />,
        run: closeAnd(() => setQuitModalOpen(true)),
      },
    ];

    for (const ws of workspaces) {
      list.push({
        id: `ws-${ws.id}`,
        group: "Switch Workspace",
        label: `Switch to Project: ${ws.name}`,
        hint: ws.rootPath,
        icon: <FolderPlus size={14} />,
        run: closeAnd(() => setActiveScope({ kind: "project", projectId: ws.id })),
      });
    }

    for (const conn of connections) {
      list.push({
        id: `conn-${conn.id}`,
        group: "Connections",
        label: `Open DB: ${conn.name} (${conn.driver} · ${conn.envTier.toUpperCase()})`,
        icon: <Database size={14} />,
        run: closeAnd(() => setActiveTab("database")),
      });
    }

    for (const svc of services) {
      list.push({
        id: `svc-${svc.specId}`,
        group: "Services",
        label: `Inspect Service: ${svc.name} (${svc.state})`,
        icon: <Activity size={14} />,
        run: closeAnd(() => setActiveTab("runtime")),
      });
    }

    return list;
  }, [
    bottomDrawerOpen,
    connections,
    openConnectionModal,
    openWorkspaceFolder,
    services,
    setActiveScope,
    setActiveTab,
    setBottomDrawerOpen,
    setCommandPaletteOpen,
    setMcpModalOpen,
    setModulesModalOpen,
    setQuitModalOpen,
    syncSnapshot,
    toggleTheme,
    workspaces,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.group.toLowerCase().includes(q) ||
        (item.hint ?? "").toLowerCase().includes(q),
    );
  }, [items, query]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query]);

  if (!commandPaletteOpen) return null;

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      setCommandPaletteOpen(false);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIdx((i) => Math.min(filtered.length - 1, i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIdx((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter" && filtered[selectedIdx]) {
      e.preventDefault();
      filtered[selectedIdx].run();
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => setCommandPaletteOpen(false)}>
      <div
        className="modal-card"
        style={{ maxWidth: 560, marginBottom: "18vh" }}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "10px 14px",
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          <Search size={15} style={{ color: "var(--text-muted)" }} />
          <input
            ref={inputRef}
            type="text"
            placeholder="Type a command, workspace, service, or connection…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            style={{
              flex: 1,
              background: "transparent",
              border: "none",
              outline: "none",
              fontSize: 13.5,
            }}
          />
          <span className="kbd">ESC</span>
        </div>

        <div style={{ maxHeight: 360, overflow: "auto", padding: 6 }}>
          {filtered.length === 0 ? (
            <div className="empty-state" style={{ padding: 20 }}>
              No matching commands.
            </div>
          ) : (
            filtered.map((item, idx) => (
              <button
                key={item.id}
                type="button"
                onClick={item.run}
                onMouseEnter={() => setSelectedIdx(idx)}
                style={{
                  width: "100%",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  padding: "7px 10px",
                  border: "none",
                  borderRadius: 6,
                  background: idx === selectedIdx ? "var(--accent-soft)" : "transparent",
                  color: idx === selectedIdx ? "var(--accent)" : "var(--text-primary)",
                  textAlign: "left",
                }}
              >
                <span style={{ display: "inline-flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                  {item.icon}
                  <span
                    style={{
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {item.label}
                  </span>
                </span>
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                  <span style={{ fontSize: 11, color: "var(--text-muted)" }}>{item.group}</span>
                  {item.hint && <span className="kbd">{item.hint}</span>}
                </span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
