import React, { useEffect, useMemo, useState } from "react";
import {
  BookmarkPlus,
  Code2,
  Cpu,
  Folder,
  FolderGit2,
  FolderInput,
  Globe,
  Layers,
  Loader2,
  Search,
  Trash2,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import { ModuleIcon } from "./ModuleIcon";
import type { ProjectTemplate, WorkspaceContext } from "../types/kova";

interface CreateProjectModalProps {
  templates: ProjectTemplate[];
  defaultParentDir: string;
  onClose: () => void;
  onCreated: (ctx: WorkspaceContext) => void;
}

type TemplateTab = "all" | "software" | "hardware" | "external";
type ExternalKind = "local" | "git";

interface SavedExternalTemplate {
  id: string;
  name: string;
  kind: ExternalKind;
  source: string;
  branch?: string;
}

const CUSTOM_TEMPLATES_KEY = "custom_project_templates";

export const CreateProjectModal: React.FC<CreateProjectModalProps> = ({
  templates,
  defaultParentDir,
  onClose,
  onCreated,
}) => {
  const [name, setName] = useState("");
  const [parentDir, setParentDir] = useState(defaultParentDir);
  const [activeTab, setActiveTab] = useState<TemplateTab>("all");
  const [templateQuery, setTemplateQuery] = useState("");
  const [templateId, setTemplateId] = useState(templates[0]?.id ?? "empty");

  // External template import states
  const [externalKind, setExternalKind] = useState<ExternalKind>("local");
  const [externalSource, setExternalSource] = useState("");
  const [externalBranch, setExternalBranch] = useState("");
  const [externalLabel, setExternalLabel] = useState("");
  const [savedExternals, setSavedExternals] = useState<SavedExternalTemplate[]>([]);

  // Git init states
  const [gitInit, setGitInit] = useState(true);
  const [defaultBranch, setDefaultBranch] = useState("main");
  const [initialCommit, setInitialCommit] = useState(true);
  const [remoteUrl, setRemoteUrl] = useState("");

  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let mounted = true;
    api
      .getSetting<SavedExternalTemplate[]>(CUSTOM_TEMPLATES_KEY)
      .then((list) => {
        if (mounted && Array.isArray(list)) {
          setSavedExternals(list);
        }
      })
      .catch(() => {});
    return () => {
      mounted = false;
    };
  }, []);

  const softwareCount = useMemo(
    () => templates.filter((t) => t.category === "software").length,
    [templates]
  );
  const hardwareCount = useMemo(
    () => templates.filter((t) => t.category === "hardware").length,
    [templates]
  );

  const filteredTemplates = useMemo(() => {
    const q = templateQuery.trim().toLowerCase();
    return templates.filter((tpl) => {
      if (activeTab === "software" && tpl.category !== "software") return false;
      if (activeTab === "hardware" && tpl.category !== "hardware") return false;
      if (!q) return true;
      return (
        tpl.name.toLowerCase().includes(q) ||
        tpl.description.toLowerCase().includes(q) ||
        tpl.id.toLowerCase().includes(q) ||
        (tpl.tags ?? []).some((tag) => tag.toLowerCase().includes(q))
      );
    });
  }, [templates, activeTab, templateQuery]);

  const handleBrowseParent = async () => {
    const picked = await api.pickDirectory("选择项目存放目录", parentDir);
    if (picked) setParentDir(picked);
  };

  const handleBrowseExternalDir = async () => {
    const picked = await api.pickDirectory("选择本地外部模版目录", externalSource || parentDir);
    if (picked) {
      setExternalSource(picked);
      if (!externalLabel.trim()) {
        const parts = picked.split(/[\\/]/).filter(Boolean);
        setExternalLabel(parts[parts.length - 1] ?? "");
      }
    }
  };

  const persistSavedExternals = async (next: SavedExternalTemplate[]) => {
    setSavedExternals(next);
    try {
      await api.setSetting(CUSTOM_TEMPLATES_KEY, next);
    } catch {
      // ignore persistence failures
    }
  };

  const handleSaveExternalPreset = async () => {
    const src = externalSource.trim();
    if (!src) {
      setError(externalKind === "local" ? "请先选择本地模版目录" : "请先填写 Git 模版仓库地址");
      return;
    }
    setError(null);
    const fallbackName =
      externalLabel.trim() ||
      src
        .replace(/\.git$/i, "")
        .split(/[\\/:]/)
        .filter(Boolean)
        .pop() ||
      "外部模版";
    const entry: SavedExternalTemplate = {
      id: `${Date.now()}`,
      name: fallbackName,
      kind: externalKind,
      source: src,
      branch: externalKind === "git" && externalBranch.trim() ? externalBranch.trim() : undefined,
    };
    const deduped = savedExternals.filter(
      (item) => !(item.kind === entry.kind && item.source === entry.source)
    );
    await persistSavedExternals([entry, ...deduped].slice(0, 20));
    setExternalLabel("");
  };

  const handleDeleteExternalPreset = async (id: string) => {
    await persistSavedExternals(savedExternals.filter((item) => item.id !== id));
  };

  const handleApplyExternalPreset = (preset: SavedExternalTemplate) => {
    setExternalKind(preset.kind);
    setExternalSource(preset.source);
    setExternalBranch(preset.branch ?? "");
    setError(null);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) {
      setError("请输入项目名称");
      return;
    }
    if (!parentDir.trim()) {
      setError("请选择保存路径");
      return;
    }
    const isExternal = activeTab === "external";
    if (isExternal && !externalSource.trim()) {
      setError(
        externalKind === "local" ? "请选择本地外部模版目录" : "请输入外部 Git 模版仓库地址"
      );
      return;
    }

    setSubmitting(true);
    setError(null);
    try {
      const ctx = await api.createProject({
        parentDir: parentDir.trim(),
        name: name.trim(),
        templateId: isExternal ? "external" : templateId,
        gitInit,
        defaultBranch: defaultBranch.trim() || "main",
        initialCommit: gitInit && initialCommit,
        remoteUrl: gitInit && remoteUrl.trim() ? remoteUrl.trim() : undefined,
        externalSourceKind: isExternal ? externalKind : undefined,
        externalSource: isExternal ? externalSource.trim() : undefined,
        externalBranch:
          isExternal && externalKind === "git" && externalBranch.trim()
            ? externalBranch.trim()
            : undefined,
      });
      onCreated(ctx);
    } catch (err) {
      setError(api.parseError(err));
    } finally {
      setSubmitting(false);
    }
  };

  const selectedBuiltin = templates.find((t) => t.id === templateId);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card modal-xl" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>创建项目</h2>
          <button className="icon-btn" onClick={onClose} aria-label="关闭">
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="modal-body">
          <div className="two-col">
            <div className="field">
              <label>项目名称</label>
              <input
                autoFocus
                type="text"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="my-project"
              />
            </div>

            <div className="field">
              <label>保存位置</label>
              <div className="input-row">
                <input
                  type="text"
                  value={parentDir}
                  onChange={(e) => setParentDir(e.target.value)}
                  placeholder="/Users/you/Projects"
                  className="mono"
                />
                <button type="button" className="btn-secondary" onClick={handleBrowseParent}>
                  <Folder size={14} /> 选择
                </button>
              </div>
            </div>
          </div>

          {name.trim() && parentDir.trim() && (
            <div className="field-hint mono" style={{ marginTop: -6 }}>
              将创建：{parentDir.replace(/[\\/]$/, "")}/{name.trim()}
            </div>
          )}

          {/* Template Selection Area */}
          <div className="field">
            <div className="template-section-head">
              <label style={{ margin: 0 }}>项目模版</label>
              <div className="template-tabs" role="tablist">
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "all"}
                  className={`template-tab-btn ${activeTab === "all" ? "active" : ""}`}
                  onClick={() => {
                    setActiveTab("all");
                    setError(null);
                  }}
                >
                  <Layers size={12} />
                  <span>全部 ({templates.length})</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "software"}
                  className={`template-tab-btn ${activeTab === "software" ? "active" : ""}`}
                  onClick={() => {
                    setActiveTab("software");
                    setError(null);
                  }}
                >
                  <Code2 size={12} />
                  <span>软件开发 ({softwareCount})</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "hardware"}
                  className={`template-tab-btn ${activeTab === "hardware" ? "active" : ""}`}
                  onClick={() => {
                    setActiveTab("hardware");
                    setError(null);
                  }}
                >
                  <Cpu size={12} />
                  <span>硬件开发 ({hardwareCount})</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === "external"}
                  className={`template-tab-btn ${activeTab === "external" ? "active" : ""}`}
                  onClick={() => {
                    setActiveTab("external");
                    setError(null);
                  }}
                >
                  <FolderInput size={12} />
                  <span>外部模版引入</span>
                </button>
              </div>
            </div>

            {activeTab !== "external" ? (
              <>
                <div className="template-search-row">
                  <div className="sidebar-search flex-1">
                    <Search size={12} className="text-muted" />
                    <input
                      type="text"
                      value={templateQuery}
                      onChange={(e) => setTemplateQuery(e.target.value)}
                      placeholder="搜索模版名称或技术栈，如 React、Rust、Go、ESP32、STM32、FPGA..."
                    />
                    {templateQuery && (
                      <button
                        type="button"
                        className="icon-btn xs"
                        onClick={() => setTemplateQuery("")}
                      >
                        <X size={11} />
                      </button>
                    )}
                  </div>
                  {selectedBuiltin && (
                    <span className="template-selected-pill truncate">
                      已选：{selectedBuiltin.name}
                    </span>
                  )}
                </div>

                <div className="template-grid template-grid-scroll">
                  {filteredTemplates.length === 0 ? (
                    <div className="empty-hint" style={{ gridColumn: "1 / -1", padding: 18 }}>
                      未找到匹配的内置模版，可切换至「外部模版引入」导入自定义脚手架
                    </div>
                  ) : (
                    filteredTemplates.map((tpl) => (
                      <button
                        key={tpl.id}
                        type="button"
                        className={`template-chip ${templateId === tpl.id ? "active" : ""}`}
                        onClick={() => setTemplateId(tpl.id)}
                      >
                        <div className="template-chip-top">
                          <div className="btn-group" style={{ minWidth: 0, gap: 6 }}>
                            <ModuleIcon name={tpl.icon} size={14} className="text-accent" />
                            <span className="template-name truncate">{tpl.name}</span>
                          </div>
                          <span className={`tpl-cat-badge ${tpl.category}`}>
                            {tpl.category === "hardware" ? "硬件" : "软件"}
                          </span>
                        </div>
                        <div className="template-desc">{tpl.description}</div>
                        {tpl.tags && tpl.tags.length > 0 && (
                          <div className="template-tags">
                            {tpl.tags.slice(0, 4).map((tag) => (
                              <span key={tag} className="tpl-tag">
                                {tag}
                              </span>
                            ))}
                          </div>
                        )}
                      </button>
                    ))
                  )}
                </div>
              </>
            ) : (
              <div className="sub-panel external-tpl-panel">
                <div className="external-kind-switch">
                  <button
                    type="button"
                    className={`btn-xs ${externalKind === "local" ? "btn-primary" : "btn-secondary"}`}
                    onClick={() => {
                      setExternalKind("local");
                      setError(null);
                    }}
                  >
                    <Folder size={12} /> 本地模版目录
                  </button>
                  <button
                    type="button"
                    className={`btn-xs ${externalKind === "git" ? "btn-primary" : "btn-secondary"}`}
                    onClick={() => {
                      setExternalKind("git");
                      setError(null);
                    }}
                  >
                    <FolderGit2 size={12} /> Git 模版仓库
                  </button>
                </div>

                {externalKind === "local" ? (
                  <div className="field">
                    <label>本地模版目录路径</label>
                    <div className="input-row">
                      <input
                        type="text"
                        value={externalSource}
                        onChange={(e) => setExternalSource(e.target.value)}
                        placeholder="/Users/you/templates/my-starter"
                        className="mono"
                      />
                      <button
                        type="button"
                        className="btn-secondary"
                        onClick={handleBrowseExternalDir}
                      >
                        <Folder size={14} /> 浏览
                      </button>
                    </div>
                    <div className="field-hint">
                      将完整复制该目录内容至新项目，并自动忽略 .git、node_modules、target、dist 等构建缓存目录。
                    </div>
                  </div>
                ) : (
                  <div className="two-col">
                    <div className="field">
                      <label>Git 模版仓库地址</label>
                      <input
                        type="text"
                        value={externalSource}
                        onChange={(e) => setExternalSource(e.target.value)}
                        placeholder="https://github.com/org/starter-template.git"
                        className="mono"
                      />
                    </div>
                    <div className="field">
                      <label>分支 / Tag（可选）</label>
                      <input
                        type="text"
                        value={externalBranch}
                        onChange={(e) => setExternalBranch(e.target.value)}
                        placeholder="默认主分支"
                      />
                    </div>
                  </div>
                )}

                {externalKind === "git" && (
                  <div className="field-hint" style={{ marginTop: -4 }}>
                    将浅克隆该模版仓库并自动剥离原 .git 历史，随后按下方选项为新项目重新初始化 Git。
                  </div>
                )}

                {/* Save current external source as reusable preset */}
                <div className="external-save-row">
                  <input
                    type="text"
                    value={externalLabel}
                    onChange={(e) => setExternalLabel(e.target.value)}
                    placeholder="备注名称（可选，保存为常用外部模版）"
                  />
                  <button
                    type="button"
                    className="btn-secondary btn-xs"
                    onClick={handleSaveExternalPreset}
                  >
                    <BookmarkPlus size={12} /> 保存模版
                  </button>
                </div>

                {savedExternals.length > 0 && (
                  <div className="saved-externals-wrap">
                    <div className="field-hint" style={{ marginBottom: 4 }}>
                      已保存的常用外部模版（点击快速填入）：
                    </div>
                    <div className="saved-externals-list">
                      {savedExternals.map((item) => {
                        const isActive =
                          item.kind === externalKind && item.source === externalSource;
                        return (
                          <div
                            key={item.id}
                            className={`saved-external-chip ${isActive ? "active" : ""}`}
                          >
                            <button
                              type="button"
                              className="saved-external-main"
                              onClick={() => handleApplyExternalPreset(item)}
                              title={item.source}
                            >
                              {item.kind === "git" ? (
                                <Globe size={12} className="text-accent" />
                              ) : (
                                <Folder size={12} className="text-accent" />
                              )}
                              <span className="truncate">{item.name}</span>
                              <span className="tpl-tag">
                                {item.kind === "git" ? "Git" : "本地"}
                              </span>
                            </button>
                            <button
                              type="button"
                              className="icon-btn xs"
                              title="移除保存的模版"
                              onClick={() => handleDeleteExternalPreset(item.id)}
                            >
                              <Trash2 size={11} />
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            )}
          </div>

          <div className="divider" />

          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={gitInit}
              onChange={(e) => setGitInit(e.target.checked)}
            />
            <span>初始化 Git 仓库</span>
          </label>

          {gitInit && (
            <div className="sub-panel">
              <div className="two-col">
                <div className="field">
                  <label>默认分支</label>
                  <input
                    type="text"
                    value={defaultBranch}
                    onChange={(e) => setDefaultBranch(e.target.value)}
                    placeholder="main"
                  />
                </div>
                <div className="field">
                  <label>云端仓库地址（可选）</label>
                  <input
                    type="text"
                    value={remoteUrl}
                    onChange={(e) => setRemoteUrl(e.target.value)}
                    placeholder="https://github.com/user/repo.git"
                  />
                </div>
              </div>
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={initialCommit}
                  onChange={(e) => setInitialCommit(e.target.checked)}
                />
                <span>同时创建首次提交（Initial commit）</span>
              </label>
            </div>
          )}

          {error && <div className="alert error">{error}</div>}

          <div className="modal-foot">
            <button type="button" className="btn-secondary" onClick={onClose}>
              取消
            </button>
            <button type="submit" className="btn-primary" disabled={submitting}>
              {submitting && <Loader2 size={14} className="spin" />}
              {activeTab === "external" ? "引入并创建项目" : "创建并打开"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
