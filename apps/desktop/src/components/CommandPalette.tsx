import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Cpu,
  Database,
  FolderPlus,
  GitBranch,
  Globe,
  Moon,
  PanelBottom,
  PanelLeft,
  Power,
  Search,
  Settings,
  ShieldCheck,
  TerminalSquare,
} from "lucide-react";
import { useI18n } from "../i18n";
import { useKovaStore } from "../state/store";

interface PaletteItem {
  id: string;
  group: string;
  label: string;
  keywords: string;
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
    requestQuit,
    bottomDrawerOpen,
    setBottomDrawerOpen,
    toggleTheme,
    toggleLanguage,
    preferences,
    updatePreferences,
    syncSnapshot,
    workspaces,
    setActiveScope,
    connections,
    services,
  } = useKovaStore();
  const { t, envLabel } = useI18n();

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
        group: t("palette.groupWorkspaces"),
        label: t("palette.goCockpit"),
        keywords: "cockpit overview diagnostics doctor remediation 总览 检修 诊断 修复",
        hint: "⌘1",
        icon: <ShieldCheck size={14} />,
        run: closeAnd(() => setActiveTab("cockpit")),
      },
      {
        id: "nav-runtime",
        group: t("palette.groupWorkspaces"),
        label: t("palette.goRuntime"),
        keywords: "runtime service dag logs jobs checks artifacts 运行态 服务 流水线 检查 产物",
        hint: "⌘2",
        icon: <Activity size={14} />,
        run: closeAnd(() => setActiveTab("runtime")),
      },
      {
        id: "nav-database",
        group: t("palette.groupWorkspaces"),
        label: t("palette.goDatabase"),
        keywords: "database db sql mysql postgres sqlite redis dbeaver schema 数据库 查询",
        hint: "⌘3",
        icon: <Database size={14} />,
        run: closeAnd(() => setActiveTab("database")),
      },
      {
        id: "nav-terminal",
        group: t("palette.groupWorkspaces"),
        label: t("palette.goTerminal"),
        keywords: "terminal pty shell zsh omz p10k 终端 命令行",
        hint: "⌘4",
        icon: <TerminalSquare size={14} />,
        run: closeAnd(() => setActiveTab("terminal")),
      },
      {
        id: "nav-git",
        group: t("palette.groupWorkspaces"),
        label: t("palette.goGit"),
        keywords: "git worktree diff docs preview convert 变更 文档 预览 转换",
        hint: "⌘5",
        icon: <GitBranch size={14} />,
        run: closeAnd(() => setActiveTab("git")),
      },
      {
        id: "act-open-ws",
        group: t("palette.groupActions"),
        label: t("palette.openWorkspace"),
        keywords: "open folder project workspace 打开 项目 目录 工作区",
        icon: <FolderPlus size={14} />,
        run: closeAnd(() => void openWorkspaceFolder()),
      },
      {
        id: "act-new-conn",
        group: t("palette.groupActions"),
        label: t("palette.newConnection"),
        keywords: "new database connection mysql postgres sqlite redis 新建 数据库 连接",
        icon: <Database size={14} />,
        run: closeAnd(() => {
          setActiveTab("database");
          openConnectionModal();
        }),
      },
      {
        id: "act-mcp",
        group: t("palette.groupActions"),
        label: t("palette.connectMcp"),
        keywords: "mcp ai agent claude codex cursor antigravity 接入",
        icon: <Cpu size={14} />,
        run: closeAnd(() => setMcpModalOpen(true)),
      },
      {
        id: "act-settings",
        group: t("palette.groupActions"),
        label: t("palette.openSettings"),
        keywords: "settings preferences modules vault language font theme 设置 偏好 模块 密钥库 语言 字体 主题",
        hint: "⌘,",
        icon: <Settings size={14} />,
        run: closeAnd(() => setModulesModalOpen(true)),
      },
      {
        id: "act-language",
        group: t("palette.groupView"),
        label: t("palette.toggleLanguage"),
        keywords: "language locale chinese english bilingual i18n 语言 中文 英文 双语",
        icon: <Globe size={14} />,
        run: closeAnd(toggleLanguage),
      },
      {
        id: "act-drawer",
        group: t("palette.groupView"),
        label: bottomDrawerOpen ? t("palette.hideDrawer") : t("palette.showDrawer"),
        keywords: "drawer console logs audit 控制台 抽屉 日志 审计",
        hint: "⌘J",
        icon: <PanelBottom size={14} />,
        run: closeAnd(() => setBottomDrawerOpen(!bottomDrawerOpen)),
      },
      {
        id: "act-theme",
        group: t("palette.groupView"),
        label: t("palette.toggleTheme"),
        keywords: "theme dark light appearance 主题 深色 浅色 外观",
        icon: <Moon size={14} />,
        run: closeAnd(toggleTheme),
      },
      {
        id: "act-nav",
        group: t("palette.groupView"),
        label: t("palette.toggleNav"),
        keywords: "sidebar nav rail collapse expand 导航 侧边栏 折叠 展开",
        icon: <PanelLeft size={14} />,
        run: closeAnd(() => updatePreferences({ navCollapsed: !preferences.navCollapsed })),
      },
      {
        id: "act-resync",
        group: t("palette.groupDaemon"),
        label: t("palette.resyncSnapshot"),
        keywords: "resync snapshot reload kovad daemon 同步 快照 守护进程",
        icon: <Activity size={14} />,
        run: closeAnd(() => void syncSnapshot()),
      },
      {
        id: "act-quit",
        group: t("palette.groupDaemon"),
        label: t("palette.quitKova"),
        keywords: "quit exit shutdown stop daemon 退出 停止",
        hint: "⌘Q",
        icon: <Power size={14} />,
        run: closeAnd(requestQuit),
      },
    ];

    for (const ws of workspaces) {
      list.push({
        id: `ws-${ws.id}`,
        group: t("palette.groupSwitchWorkspace"),
        label: t("palette.switchProject", { name: ws.name }),
        keywords: `project workspace ${ws.name} ${ws.rootPath}`,
        hint: ws.rootPath,
        icon: <FolderPlus size={14} />,
        run: closeAnd(() => setActiveScope({ kind: "project", projectId: ws.id })),
      });
    }

    for (const conn of connections) {
      list.push({
        id: `conn-${conn.id}`,
        group: t("palette.groupConnections"),
        label: t("palette.openDb", {
          name: conn.name,
          driver: conn.driver,
          env: envLabel(conn.envTier),
        }),
        keywords: `db database connection ${conn.name} ${conn.driver} ${conn.envTier}`,
        icon: <Database size={14} />,
        run: closeAnd(() => setActiveTab("database")),
      });
    }

    for (const svc of services) {
      list.push({
        id: `svc-${svc.specId}`,
        group: t("palette.groupServices"),
        label: t("palette.inspectService", { name: svc.name, state: svc.state }),
        keywords: `service runtime ${svc.name} ${svc.specId} ${svc.state}`,
        icon: <Activity size={14} />,
        run: closeAnd(() => setActiveTab("runtime")),
      });
    }

    return list;
  }, [
    bottomDrawerOpen,
    connections,
    envLabel,
    openConnectionModal,
    openWorkspaceFolder,
    preferences.navCollapsed,
    requestQuit,
    services,
    setActiveScope,
    setActiveTab,
    setBottomDrawerOpen,
    setCommandPaletteOpen,
    setMcpModalOpen,
    setModulesModalOpen,
    syncSnapshot,
    t,
    toggleLanguage,
    toggleTheme,
    updatePreferences,
    workspaces,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.group.toLowerCase().includes(q) ||
        item.keywords.toLowerCase().includes(q) ||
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
        style={{ maxWidth: 580, marginBottom: "18vh" }}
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
            placeholder={t("palette.placeholder")}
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
              {t("palette.empty")}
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
