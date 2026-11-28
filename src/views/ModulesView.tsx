import React, { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  Check,
  Clock,
  Download,
  FolderOpen,
  FolderPlus,
  Puzzle,
  RefreshCw,
  Store,
  Trash2,
} from "lucide-react";
import * as api from "../api/kova";
import { ModuleIcon } from "../components/ModuleIcon";
import type { KernelInfo, LoadedModule, OfficialCatalogEntry } from "../types/kova";

interface ModulesViewProps {
  modules: LoadedModule[];
  kernelInfo: KernelInfo | null;
  standalone?: boolean;
  onBack?: () => void;
  onModulesChanged: () => Promise<void>;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const SCOPE_LABELS: Record<string, string> = {
  project: "项目",
  global: "工具箱",
  both: "通用",
};

const CATEGORY_LABELS: Record<string, string> = {
  software: "软件工程",
  hardware: "硬件开发",
  "office-docs": "办公文档",
  "dev-docs": "开发文档",
  utility: "实用工具",
};

export const ModulesView: React.FC<ModulesViewProps> = ({
  modules,
  kernelInfo,
  standalone,
  onBack,
  onModulesChanged,
  onNotify,
}) => {
  const [busyId, setBusyId] = useState<string | null>(null);
  const [catalog, setCatalog] = useState<OfficialCatalogEntry[]>([]);

  const refreshCatalog = useCallback(async () => {
    try {
      const list = await api.listOfficialCatalog();
      setCatalog(list);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    refreshCatalog();
  }, [refreshCatalog, modules]);

  const handleReload = async () => {
    setBusyId("__reload__");
    try {
      await api.reloadModules();
      await onModulesChanged();
      await refreshCatalog();
      onNotify("ok", "已重新加载模块");
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleAddDir = async () => {
    const picked = await api.pickDirectory("添加本地模块目录");
    if (!picked) return;
    setBusyId("__add__");
    try {
      await api.addModuleDir(picked);
      await onModulesChanged();
      onNotify("ok", "已导入本地模块");
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleToggleEnabled = async (mod: LoadedModule) => {
    setBusyId(mod.manifest.id);
    try {
      await api.setModuleEnabled(mod.manifest.id, !mod.enabled);
      await onModulesChanged();
      onNotify("ok", !mod.enabled ? `已启用 ${mod.manifest.name}` : `已停用 ${mod.manifest.name}`);
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (mod: LoadedModule) => {
    const ok = window.confirm(`确认删除模块“${mod.manifest.name}”吗？`);
    if (!ok) return;
    setBusyId(mod.manifest.id);
    try {
      await api.deleteModule(mod.manifest.id);
      await onModulesChanged();
      await refreshCatalog();
      onNotify("ok", `已删除 ${mod.manifest.name}`);
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleComingSoonClick = (entry: OfficialCatalogEntry) => {
    onNotify("ok", `「${entry.name}」正在开发中，暂未开放下载`);
  };

  const handleInstallOfficial = async (entry: OfficialCatalogEntry) => {
    if (entry.comingSoon) {
      handleComingSoonClick(entry);
      return;
    }
    setBusyId(`install:${entry.id}`);
    try {
      await api.installOfficialModule(entry.id);
      await onModulesChanged();
      await refreshCatalog();
      onNotify("ok", `已启用官方模块 ${entry.name}`);
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className={standalone ? "standalone-page" : "page-scroll"}>
      {standalone && <div className="titlebar-drag" data-tauri-drag-region />}
      <div className={standalone ? "standalone-inner" : ""}>
        <div className="page-header">
          <div className="btn-group">
            {standalone && onBack && (
              <button className="btn-ghost btn-sm" onClick={onBack}>
                <ArrowLeft size={14} /> 返回首页
              </button>
            )}
            <div>
              <h2>模块管理</h2>
              {kernelInfo && (
                <p className="text-muted mono" style={{ fontSize: 11.5 }}>
                  当前运行环境：{kernelInfo.os} / {kernelInfo.arch}
                </p>
              )}
            </div>
          </div>

          <div className="btn-group">
            {kernelInfo && (
              <button
                className="btn-ghost btn-sm"
                onClick={() => api.openInFileManager(kernelInfo.userModulesDir)}
              >
                <FolderOpen size={13} /> 模块目录
              </button>
            )}
            <button className="btn-secondary btn-sm" onClick={handleAddDir} disabled={busyId !== null}>
              <FolderPlus size={13} /> 导入本地模块
            </button>
            <button className="btn-primary btn-sm" onClick={handleReload} disabled={busyId !== null}>
              <RefreshCw size={13} /> 刷新
            </button>
          </div>
        </div>

        {/* Installed Modules */}
        <section className="action-section">
          <div className="section-label">已安装模块 ({modules.length})</div>
          {modules.length === 0 ? (
            <div className="card-surface empty-hint">暂无已安装模块</div>
          ) : (
            <div className="module-grid">
              {modules.map((m) => (
                <div
                  key={m.manifest.id}
                  className={`card-surface module-item-card ${m.enabled && m.compatible ? "" : "is-disabled"}`}
                >
                  <div className="module-item-top">
                    <div className="btn-group" style={{ minWidth: 0 }}>
                      <ModuleIcon
                        name={m.manifest.icon}
                        ui={m.manifest.ui}
                        size={16}
                        className="text-accent"
                      />
                      <strong className="truncate">{m.manifest.name}</strong>
                      <span className="pill-code mono">v{m.manifest.version}</span>
                    </div>

                    <div className="btn-group" style={{ flexShrink: 0 }}>
                      <button
                        type="button"
                        role="switch"
                        aria-checked={m.enabled}
                        className={`switch-pill ${m.enabled ? "on" : "off"}`}
                        disabled={busyId !== null || !m.compatible}
                        onClick={() => handleToggleEnabled(m)}
                        title={
                          !m.compatible
                            ? m.incompatibilityReason || "不支持当前系统"
                            : m.enabled
                              ? "停用模块"
                              : "启用模块"
                        }
                      >
                        <span className="switch-knob" />
                      </button>
                      <button
                        className="icon-btn xs danger"
                        disabled={busyId !== null}
                        onClick={() => handleDelete(m)}
                        title="删除模块"
                      >
                        <Trash2 size={13} />
                      </button>
                    </div>
                  </div>

                  <p className="text-muted" style={{ fontSize: 12.5, margin: "8px 0 10px" }}>
                    {m.manifest.description}
                  </p>

                  {!m.compatible && (
                    <div className="module-incompat-banner">
                      <AlertTriangle size={12} />
                      <span>{m.incompatibilityReason || "当前系统不支持"}</span>
                    </div>
                  )}

                  <div className="module-item-foot">
                    <div className="btn-group" style={{ flexWrap: "wrap" }}>
                      <span className={`source-tag ${m.source}`}>
                        {m.source === "builtin"
                          ? "官方"
                          : m.source === "user"
                            ? "用户"
                            : "本地"}
                      </span>
                      <span className="pill-code">
                        {CATEGORY_LABELS[m.manifest.category] ?? m.manifest.category}
                      </span>
                      <span className="pill-code">
                        {SCOPE_LABELS[m.manifest.scope] ?? m.manifest.scope}
                      </span>
                      <span className="text-muted" style={{ fontSize: 11.5 }}>
                        {m.compatible ? (m.enabled ? "已启用" : "已停用") : "不兼容"}
                      </span>
                    </div>

                    <button
                      className="btn-ghost btn-xs"
                      onClick={() => api.openInFileManager(m.dir)}
                    >
                      <FolderOpen size={12} /> 目录
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>

        {/* Official Module Store */}
        <section className="action-section">
          <div className="section-label store-section-title">
            <Store size={13} />
            <span>模块商店（官方目录）</span>
          </div>

          <div className="store-grid">
            {catalog.map((entry) => (
              <div
                key={entry.id}
                className={`card-surface store-card ${entry.comingSoon ? "is-coming-soon" : ""}`}
                onClick={entry.comingSoon ? () => handleComingSoonClick(entry) : undefined}
                role={entry.comingSoon ? "button" : undefined}
                tabIndex={entry.comingSoon ? 0 : undefined}
                onKeyDown={
                  entry.comingSoon
                    ? (e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          handleComingSoonClick(entry);
                        }
                      }
                    : undefined
                }
              >
                <div className="module-item-top">
                  <div className="btn-group" style={{ minWidth: 0, flex: 1 }}>
                    <ModuleIcon name={entry.icon} size={16} className="text-accent" />
                    <strong className="truncate">{entry.name}</strong>
                    <span className="source-tag builtin">官方</span>
                  </div>

                  {entry.comingSoon ? (
                    <button
                      type="button"
                      className="store-coming-soon-btn"
                      onClick={(e) => {
                        e.stopPropagation();
                        handleComingSoonClick(entry);
                      }}
                    >
                      <Clock size={12} /> 正在开发中
                    </button>
                  ) : entry.installed ? (
                    <span className="store-installed-badge">
                      <Check size={12} /> 已安装
                    </span>
                  ) : (
                    <button
                      className="btn-primary btn-xs"
                      style={{ flexShrink: 0, whiteSpace: "nowrap" }}
                      disabled={busyId !== null || !entry.compatible}
                      onClick={() => handleInstallOfficial(entry)}
                    >
                      <Download size={12} /> 安装
                    </button>
                  )}
                </div>
                <p className="text-muted" style={{ fontSize: 12.5, margin: "8px 0 8px" }}>
                  {entry.description}
                </p>
                <div className="btn-group" style={{ flexWrap: "wrap" }}>
                  <span className="pill-code">
                    {CATEGORY_LABELS[entry.category] ?? entry.category}
                  </span>
                  <span className="pill-code">
                    {SCOPE_LABELS[entry.scope] ?? entry.scope}
                  </span>
                  {entry.comingSoon && (
                    <span className="pill-code store-dev-tag">暂未开放下载</span>
                  )}
                </div>
              </div>
            ))}

            {/* Future official module slots */}
            <div className="store-slot-card">
              <div className="store-slot-icon">
                <Store size={18} />
              </div>
              <div className="store-slot-lines">
                <div className="slot-bar wide" />
                <div className="slot-bar short" />
              </div>
            </div>
            <div className="store-slot-card">
              <div className="store-slot-icon">
                <Puzzle size={18} />
              </div>
              <div className="store-slot-lines">
                <div className="slot-bar wide" />
                <div className="slot-bar short" />
              </div>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
};
