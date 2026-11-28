import React from "react";
import {
  Clock,
  CloudDownload,
  FolderOpen,
  FolderPlus,
  Plug,
  Puzzle,
  Trash2,
  Wrench,
} from "lucide-react";
import kovaIconUrl from "../assets/kova-icon.png";
import type { ProjectRecord } from "../types/kova";

interface WelcomeViewProps {
  recentProjects: ProjectRecord[];
  moduleCount: number;
  onClickCreate: () => void;
  onClickOpen: () => void;
  onClickClone: () => void;
  onClickToolbox: () => void;
  onOpenRecent: (project: ProjectRecord) => void;
  onRemoveRecent: (projectId: string) => void;
  onOpenModules: () => void;
  mcpOnline?: boolean;
  onOpenMcpModal: () => void;
}

function formatShortPath(path: string): string {
  return path.replace(/^(\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)/, "~");
}

function formatRelativeDate(iso: string): string {
  const diff = Date.now() - new Date(iso).getTime();
  if (Number.isNaN(diff) || diff < 0) return "";
  const mins = Math.floor(diff / 60000);
  if (mins < 1) return "刚刚";
  if (mins < 60) return `${mins} 分钟前`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} 小时前`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days} 天前`;
  return new Date(iso).toLocaleDateString("zh-CN");
}

export const WelcomeView: React.FC<WelcomeViewProps> = ({
  recentProjects,
  moduleCount,
  onClickCreate,
  onClickOpen,
  onClickClone,
  onClickToolbox,
  onOpenRecent,
  onRemoveRecent,
  onOpenModules,
  mcpOnline,
  onOpenMcpModal,
}) => {
  return (
    <div className="welcome-shell">
      <div className="titlebar-drag" data-tauri-drag-region />

      <main className="welcome-main">
        <div className="welcome-brand">
          <img src={kovaIconUrl} alt="Kova" className="brand-icon-img" />
          <h1>Kova</h1>
          <p>跨平台伴侣工程控制平面 · 模块定义，内核执行</p>
        </div>

        <div className="welcome-hero-actions">
          <button className="hero-card" onClick={onClickCreate}>
            <div className="hero-icon blue">
              <FolderPlus size={26} strokeWidth={1.8} />
            </div>
            <div className="hero-title">创建项目</div>
            <div className="hero-desc">覆盖常用软件/硬件模版，支持本地与 Git 外部模版引入</div>
          </button>

          <button className="hero-card" onClick={onClickOpen}>
            <div className="hero-icon green">
              <FolderOpen size={26} strokeWidth={1.8} />
            </div>
            <div className="hero-title">打开项目</div>
            <div className="hero-desc">打开电脑上已有的项目目录</div>
          </button>

          <button className="hero-card" onClick={onClickClone}>
            <div className="hero-icon purple">
              <CloudDownload size={26} strokeWidth={1.8} />
            </div>
            <div className="hero-title">克隆项目</div>
            <div className="hero-desc">从云端 Git 仓库拉取到本地</div>
          </button>

          <button className="hero-card" onClick={onClickToolbox}>
            <div className="hero-icon amber">
              <Wrench size={26} strokeWidth={1.8} />
            </div>
            <div className="hero-title">独立工具箱</div>
            <div className="hero-desc">无需打开项目，直接使用文档转换、预览对比与开发工具</div>
          </button>
        </div>

        {recentProjects.length > 0 && (
          <section className="recent-section">
            <div className="recent-header">
              <Clock size={13} />
              <span>最近打开</span>
            </div>
            <div className="recent-list">
              {recentProjects.slice(0, 6).map((proj) => (
                <div
                  key={proj.id}
                  className="recent-item"
                  onClick={() => onOpenRecent(proj)}
                  role="button"
                  tabIndex={0}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") onOpenRecent(proj);
                  }}
                >
                  <div className="recent-info">
                    <span className="recent-name">{proj.name}</span>
                    <span className="recent-path mono">{formatShortPath(proj.rootPath)}</span>
                  </div>
                  <div className="recent-right">
                    <span className="recent-time">{formatRelativeDate(proj.lastOpenedAt)}</span>
                    <button
                      className="icon-btn subtle"
                      title="从最近列表移除"
                      onClick={(e) => {
                        e.stopPropagation();
                        onRemoveRecent(proj.id);
                      }}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </section>
        )}
      </main>

      <footer className="welcome-footer">
        <button className="btn-ghost btn-sm" onClick={onOpenModules}>
          <Puzzle size={14} />
          <span>模块管理 ({moduleCount})</span>
        </button>
        <button className="btn-ghost btn-sm" onClick={onOpenMcpModal}>
          <span className={`wb-status-lamp ${mcpOnline ? "lamp-green" : "lamp-yellow"}`} />
          <Plug size={14} />
          <span>AI Agent / MCP 接入</span>
        </button>
      </footer>
    </div>
  );
};
