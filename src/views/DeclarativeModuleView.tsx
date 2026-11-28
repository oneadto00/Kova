import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Copy,
  Eye,
  File,
  Files,
  Folder,
  FolderOpen,
  Loader2,
  Play,
  RefreshCw,
  Search,
  X,
  XCircle,
} from "lucide-react";
import * as api from "../api/kova";
import { ModuleIcon } from "../components/ModuleIcon";
import type {
  ActionArtifact,
  ActionInputDef,
  ActionResult,
  ActionTable,
  ExecutionScope,
  LoadedModule,
  ModuleActionDef,
  SelectOption,
  TaskRunRecord,
} from "../types/kova";

interface DeclarativeModuleViewProps {
  scope: ExecutionScope;
  module: LoadedModule;
  runs?: TaskRunRecord[];
  liveOutputs?: Record<string, string[]>;
  /** M2 hook: preview an output artifact in a workbench tab */
  onPreviewArtifact?: (artifact: ActionArtifact) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const SCOPE_LABELS: Record<string, string> = {
  project: "仅项目",
  global: "仅工具箱",
  both: "项目 + 工具箱",
};

const CATEGORY_LABELS: Record<string, string> = {
  software: "软件工程",
  hardware: "硬件开发",
  "office-docs": "办公文档",
  "dev-docs": "开发文档",
  utility: "通用工具",
};

const ResultTable: React.FC<{ table: ActionTable }> = ({ table }) => {
  const [filter, setFilter] = useState("");
  const query = filter.trim().toLowerCase();
  const filteredRows = useMemo(() => {
    if (!query) return table.rows;
    return table.rows.filter((row) =>
      row.some((cell) => String(cell ?? "").toLowerCase().includes(query))
    );
  }, [table.rows, query]);

  return (
    <div className="result-table-wrap">
      {table.rows.length > 3 && (
        <div className="result-table-toolbar">
          <div className="result-table-search">
            <Search size={12} className="text-muted" />
            <input
              type="text"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={`筛选 ${table.rows.length} 行...`}
            />
            {filter && (
              <button className="icon-btn xs" onClick={() => setFilter("")}>
                <X size={11} />
              </button>
            )}
          </div>
          <span className="text-muted mono" style={{ fontSize: 11 }}>
            {filteredRows.length}/{table.rows.length}
          </span>
        </div>
      )}
      <div className="result-table-scroll">
        <table className="result-table">
          <thead>
            <tr>
              {table.columns.map((col, idx) => (
                <th key={idx}>{col}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {filteredRows.length === 0 ? (
              <tr>
                <td colSpan={Math.max(table.columns.length, 1)} className="text-muted">
                  无匹配行
                </td>
              </tr>
            ) : (
              filteredRows.map((row, rIdx) => (
                <tr key={rIdx}>
                  {table.columns.map((_, cIdx) => (
                    <td key={cIdx} className="mono">
                      {row[cIdx] ?? ""}
                    </td>
                  ))}
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
};

/** Safe lightweight markdown block viewer (zero dangerouslySetInnerHTML). */
const SafeMarkdownPreview: React.FC<{ markdown: string }> = ({ markdown }) => {
  const lines = markdown.split(/\r?\n/);
  const blocks: React.ReactNode[] = [];
  let inCode = false;
  let codeLines: string[] = [];

  lines.forEach((line, idx) => {
    if (line.trim().startsWith("```")) {
      if (inCode) {
        blocks.push(
          <pre key={`code-${idx}`} className="md-preview-code mono">
            {codeLines.join("\n")}
          </pre>
        );
        codeLines = [];
        inCode = false;
      } else {
        inCode = true;
      }
      return;
    }
    if (inCode) {
      codeLines.push(line);
      return;
    }
    if (line.startsWith("### ")) {
      blocks.push(<h5 key={idx} className="md-preview-h3">{line.slice(4)}</h5>);
    } else if (line.startsWith("## ")) {
      blocks.push(<h4 key={idx} className="md-preview-h2">{line.slice(3)}</h4>);
    } else if (line.startsWith("# ")) {
      blocks.push(<h3 key={idx} className="md-preview-h1">{line.slice(2)}</h3>);
    } else if (line.trim().startsWith("- ") || line.trim().startsWith("* ")) {
      blocks.push(
        <div key={idx} className="md-preview-li">
          • {line.trim().slice(2)}
        </div>
      );
    } else if (line.trim().length > 0) {
      blocks.push(<p key={idx} className="md-preview-p">{line}</p>);
    }
  });

  if (inCode && codeLines.length > 0) {
    blocks.push(
      <pre key="code-eof" className="md-preview-code mono">
        {codeLines.join("\n")}
      </pre>
    );
  }

  return <div className="md-preview-card">{blocks}</div>;
};

export const DeclarativeModuleView: React.FC<DeclarativeModuleViewProps> = ({
  scope,
  module,
  runs = [],
  liveOutputs = {},
  onPreviewArtifact,
  onNotify,
}) => {
  const [formValues, setFormValues] = useState<Record<string, Record<string, unknown>>>({});
  const [runningIds, setRunningIds] = useState<Set<string>>(() => new Set());
  const [results, setResults] = useState<Record<string, ActionResult>>({});
  const [dynamicOptions, setDynamicOptions] = useState<Record<string, SelectOption[]>>({});
  const [loadingQueries, setLoadingQueries] = useState<Set<string>>(() => new Set());

  const scopeKey = scope.kind === "project" ? `p:${scope.projectId}` : `g:${scope.cwd ?? ""}`;

  const fetchDynamicOptions = useCallback(
    async (actionId: string, inp: ActionInputDef) => {
      if (!inp.optionsQuery) return;
      const key = `${actionId}:${inp.name}`;
      setLoadingQueries((prev) => new Set(prev).add(key));
      try {
        const res = await api.queryModuleScoped<unknown>(scope, module.manifest.id, inp.optionsQuery, {});
        const opts: SelectOption[] = Array.isArray(res)
          ? res
              .map((item) => {
                if (typeof item === "string") return { label: item, value: item };
                if (item && typeof item === "object") {
                  const o = item as { label?: unknown; value?: unknown };
                  if (o.value !== undefined) {
                    return {
                      label: String(o.label ?? o.value),
                      value: String(o.value),
                    };
                  }
                }
                return null;
              })
              .filter((x): x is SelectOption => x !== null)
          : [];
        setDynamicOptions((prev) => ({ ...prev, [key]: opts }));
      } catch (err) {
        onNotify("error", `拉取动态选项失败：${api.parseError(err)}`);
      } finally {
        setLoadingQueries((prev) => {
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [scopeKey, module.manifest.id, onNotify]
  );

  // Auto-load all dynamicSelect queries on mount / scope switch
  useEffect(() => {
    for (const action of module.manifest.actions) {
      for (const inp of action.inputs) {
        if (inp.type === "dynamicSelect" && inp.optionsQuery) {
          fetchDynamicOptions(action.id, inp);
        }
      }
    }
  }, [module.manifest.actions, fetchDynamicOptions]);

  const getFieldValue = (action: ModuleActionDef, inp: ActionInputDef) => {
    const map = formValues[action.id];
    if (map && inp.name in map) return map[inp.name];
    if (inp.type === "files") {
      return Array.isArray(inp.defaultValue) ? inp.defaultValue : [];
    }
    if (inp.type === "dynamicSelect") {
      const dyn = dynamicOptions[`${action.id}:${inp.name}`];
      if (inp.defaultValue !== undefined && inp.defaultValue !== null) return inp.defaultValue;
      return dyn?.[0]?.value ?? "";
    }
    if (inp.type === "select") {
      if (inp.defaultValue !== undefined && inp.defaultValue !== null) return inp.defaultValue;
      return inp.options[0]?.value ?? "";
    }
    return inp.defaultValue ?? "";
  };

  const setFieldValue = (actionId: string, name: string, value: unknown) => {
    setFormValues((prev) => ({
      ...prev,
      [actionId]: { ...(prev[actionId] ?? {}), [name]: value },
    }));
  };

  const runAction = async (action: ModuleActionDef) => {
    if (action.danger) {
      const msg = action.confirmMessage || `确定执行高危操作“${action.label}”吗？`;
      if (!window.confirm(msg)) return;
    }

    const inputs: Record<string, unknown> = {};
    for (const inp of action.inputs) {
      const val = getFieldValue(action, inp);
      if (inp.required) {
        const empty =
          inp.type === "files"
            ? !Array.isArray(val) || val.length === 0
            : String(val ?? "").trim() === "";
        if (empty) {
          onNotify("error", `请填写“${inp.label}”`);
          return;
        }
      }
      inputs[inp.name] = val;
    }

    setRunningIds((prev) => new Set(prev).add(action.id));
    try {
      const res = await api.invokeModuleActionScoped(scope, module.manifest.id, action.id, inputs);
      setResults((prev) => ({ ...prev, [action.id]: res }));
      onNotify(res.ok ? "ok" : "error", res.summary || (res.ok ? "执行完成" : "执行失败"));
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setRunningIds((prev) => {
        const next = new Set(prev);
        next.delete(action.id);
        return next;
      });
    }
  };

  // Group actions cleanly
  const grouped = new Map<string, ModuleActionDef[]>();
  for (const act of module.manifest.actions) {
    const g = act.group || "操作";
    const arr = grouped.get(g) ?? [];
    arr.push(act);
    grouped.set(g, arr);
  }

  const findLiveStreamLines = (actionId: string): string[] => {
    const activeRun = runs.find(
      (r) => r.status === "running" && r.moduleId === module.manifest.id && r.actionId === actionId
    );
    if (!activeRun) return [];
    return liveOutputs[activeRun.runId] ?? [];
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <div className="btn-group" style={{ marginBottom: 4 }}>
            <ModuleIcon name={module.manifest.icon} ui={module.manifest.ui} size={18} className="text-accent" />
            <h2 style={{ margin: 0 }}>{module.manifest.name}</h2>
          </div>
          <p className="text-muted">
            {module.manifest.description || "由模块定义并由 Kova 内核执行"}
          </p>
        </div>
        <div className="btn-group">
          <span className="pill-code">{CATEGORY_LABELS[module.manifest.category] ?? module.manifest.category}</span>
          <span className="pill-code">{SCOPE_LABELS[module.manifest.scope] ?? module.manifest.scope}</span>
          <span className="pill-code mono">v{module.manifest.version}</span>
          <button
            className="btn-secondary btn-sm"
            onClick={() => api.openInFileManager(module.dir)}
            title="在文件管理器中查看模块目录"
          >
            <Folder size={13} /> 模块目录
          </button>
        </div>
      </div>

      {!module.compatible && (
        <div className="alert error" style={{ marginBottom: 16 }}>
          {module.incompatibilityReason || "此模块与当前操作系统不兼容"}
        </div>
      )}

      {module.manifest.actions.length === 0 ? (
        <div className="card-surface">
          <p className="text-muted">此模块尚未在 module.json 中声明可执行动作。</p>
        </div>
      ) : (
        Array.from(grouped.entries()).map(([groupName, actions]) => (
          <section key={groupName} className="action-section">
            <div className="section-label">{groupName}</div>
            <div className="action-cards-grid">
              {actions.map((action) => {
                const res = results[action.id];
                const isRunning = runningIds.has(action.id);
                const streamLines = isRunning ? findLiveStreamLines(action.id) : [];

                return (
                  <div key={action.id} className="action-card">
                    <div className="action-card-head">
                      <div style={{ minWidth: 0 }}>
                        <div className="action-card-title">
                          {action.danger && <AlertTriangle size={14} className="text-danger" />}
                          <span>{action.label}</span>
                        </div>
                        {action.description && (
                          <div className="action-card-desc">{action.description}</div>
                        )}
                      </div>
                      <button
                        className={action.danger ? "btn-danger btn-sm" : "btn-primary btn-sm"}
                        onClick={() => runAction(action)}
                        disabled={isRunning || !module.compatible}
                      >
                        {isRunning ? <Loader2 size={13} className="spin" /> : <Play size={13} />}
                        {isRunning ? "运行中" : "运行"}
                      </button>
                    </div>

                    {action.inputs.length > 0 && (
                      <div className="action-inputs">
                        {action.inputs.map((inp) => {
                          const val = getFieldValue(action, inp);

                          if (inp.type === "boolean") {
                            return (
                              <label key={inp.name} className="checkbox-row">
                                <input
                                  type="checkbox"
                                  checked={Boolean(val)}
                                  onChange={(e) =>
                                    setFieldValue(action.id, inp.name, e.target.checked)
                                  }
                                />
                                <span>{inp.label}</span>
                              </label>
                            );
                          }

                          if (inp.type === "select") {
                            return (
                              <div key={inp.name} className="field">
                                <label>{inp.label}</label>
                                <select
                                  value={String(val ?? "")}
                                  onChange={(e) =>
                                    setFieldValue(action.id, inp.name, e.target.value)
                                  }
                                >
                                  {inp.options.map((opt) => (
                                    <option key={opt.value} value={opt.value}>
                                      {opt.label}
                                    </option>
                                  ))}
                                </select>
                              </div>
                            );
                          }

                          if (inp.type === "dynamicSelect") {
                            const qKey = `${action.id}:${inp.name}`;
                            const dynOpts = dynamicOptions[qKey] ?? inp.options ?? [];
                            const isQBusy = loadingQueries.has(qKey);
                            return (
                              <div key={inp.name} className="field">
                                <label>{inp.label}</label>
                                <div className="input-row">
                                  <select
                                    value={String(val ?? "")}
                                    onChange={(e) =>
                                      setFieldValue(action.id, inp.name, e.target.value)
                                    }
                                    disabled={isQBusy}
                                  >
                                    {dynOpts.length === 0 ? (
                                      <option value="">
                                        {isQBusy ? "正在加载选项..." : "暂无可用选项"}
                                      </option>
                                    ) : (
                                      dynOpts.map((opt) => (
                                        <option key={opt.value} value={opt.value}>
                                          {opt.label}
                                        </option>
                                      ))
                                    )}
                                  </select>
                                  <button
                                    type="button"
                                    className="btn-secondary btn-sm"
                                    onClick={() => fetchDynamicOptions(action.id, inp)}
                                    disabled={isQBusy}
                                    title="刷新选项"
                                  >
                                    <RefreshCw size={12} className={isQBusy ? "spin" : ""} />
                                  </button>
                                </div>
                              </div>
                            );
                          }

                          if (inp.type === "file") {
                            const strVal = String(val ?? "");
                            return (
                              <div key={inp.name} className="field">
                                <label>{inp.label}</label>
                                <div className="input-row">
                                  <input
                                    type="text"
                                    className="mono"
                                    value={strVal}
                                    placeholder={inp.placeholder || "选择文件路径..."}
                                    onChange={(e) =>
                                      setFieldValue(action.id, inp.name, e.target.value)
                                    }
                                  />
                                  <button
                                    type="button"
                                    className="btn-secondary btn-sm"
                                    onClick={async () => {
                                      const picked = await api.pickFile(inp.label, inp.filters);
                                      if (picked) setFieldValue(action.id, inp.name, picked);
                                    }}
                                  >
                                    <File size={12} /> 选择文件
                                  </button>
                                  {strVal && (
                                    <button
                                      type="button"
                                      className="icon-btn xs"
                                      onClick={() => setFieldValue(action.id, inp.name, "")}
                                      title="清空"
                                    >
                                      <X size={12} />
                                    </button>
                                  )}
                                </div>
                              </div>
                            );
                          }

                          if (inp.type === "files") {
                            const list = Array.isArray(val) ? (val as string[]) : [];
                            return (
                              <div key={inp.name} className="field">
                                <div className="input-row" style={{ justifyContent: "space-between" }}>
                                  <label>{inp.label}</label>
                                  <button
                                    type="button"
                                    className="btn-secondary btn-xs"
                                    onClick={async () => {
                                      const picked = await api.pickFiles(inp.label, inp.filters);
                                      if (picked.length > 0) {
                                        const merged = Array.from(new Set([...list, ...picked]));
                                        setFieldValue(action.id, inp.name, merged);
                                      }
                                    }}
                                  >
                                    <Files size={12} /> 添加文件
                                  </button>
                                </div>
                                {list.length === 0 ? (
                                  <div className="file-chips-empty">
                                    {inp.placeholder || "未选择文件，点击右上角添加（支持多选）"}
                                  </div>
                                ) : (
                                  <div className="file-chips-list">
                                    {list.map((fp) => (
                                      <div key={fp} className="file-chip">
                                        <File size={11} className="text-muted" />
                                        <span className="mono truncate" title={fp}>
                                          {fp}
                                        </span>
                                        <button
                                          type="button"
                                          className="icon-btn xs"
                                          onClick={() =>
                                            setFieldValue(
                                              action.id,
                                              inp.name,
                                              list.filter((item) => item !== fp)
                                            )
                                          }
                                          title="移除"
                                        >
                                          <X size={11} />
                                        </button>
                                      </div>
                                    ))}
                                  </div>
                                )}
                              </div>
                            );
                          }

                          if (inp.type === "dir") {
                            const strVal = String(val ?? "");
                            return (
                              <div key={inp.name} className="field">
                                <label>{inp.label}</label>
                                <div className="input-row">
                                  <input
                                    type="text"
                                    className="mono"
                                    value={strVal}
                                    placeholder={inp.placeholder || "选择目录路径..."}
                                    onChange={(e) =>
                                      setFieldValue(action.id, inp.name, e.target.value)
                                    }
                                  />
                                  <button
                                    type="button"
                                    className="btn-secondary btn-sm"
                                    onClick={async () => {
                                      const picked = await api.pickDirectory(inp.label);
                                      if (picked) setFieldValue(action.id, inp.name, picked);
                                    }}
                                  >
                                    <FolderOpen size={12} /> 选择目录
                                  </button>
                                  {strVal && (
                                    <button
                                      type="button"
                                      className="icon-btn xs"
                                      onClick={() => setFieldValue(action.id, inp.name, "")}
                                      title="清空"
                                    >
                                      <X size={12} />
                                    </button>
                                  )}
                                </div>
                              </div>
                            );
                          }

                          if (inp.type === "textarea") {
                            return (
                              <div key={inp.name} className="field">
                                <label>{inp.label}</label>
                                <textarea
                                  rows={3}
                                  value={String(val ?? "")}
                                  placeholder={inp.placeholder}
                                  onChange={(e) =>
                                    setFieldValue(action.id, inp.name, e.target.value)
                                  }
                                />
                              </div>
                            );
                          }

                          return (
                            <div key={inp.name} className="field">
                              <label>{inp.label}</label>
                              <input
                                type="text"
                                value={String(val ?? "")}
                                placeholder={inp.placeholder}
                                onChange={(e) =>
                                  setFieldValue(action.id, inp.name, e.target.value)
                                }
                              />
                            </div>
                          );
                        })}
                      </div>
                    )}

                    {/* Live streaming log while running */}
                    {isRunning && (
                      <div className="action-output live">
                        <div className="action-output-head">
                          <Loader2 size={12} className="spin text-accent" />
                          <span>实时输出</span>
                        </div>
                        <pre className="action-output-pre mono">
                          {streamLines.length > 0 ? streamLines.join("\n") : "内核执行中..."}
                        </pre>
                      </div>
                    )}

                    {/* Completed structured result */}
                    {!isRunning && res && (
                      <div className={`action-output ${res.ok ? "ok" : "err"}`}>
                        <div className="action-output-head">
                          {res.ok ? (
                            <CheckCircle2 size={13} className="text-success" />
                          ) : (
                            <XCircle size={13} className="text-danger" />
                          )}
                          <span className="truncate">{res.summary || (res.ok ? "完成" : "失败")}</span>
                          <span className="text-muted mono" style={{ marginLeft: "auto", flexShrink: 0 }}>
                            {res.durationMs}ms
                          </span>
                          {(res.stdout || res.stderr) && (
                            <button
                              type="button"
                              className="icon-btn xs"
                              title="复制输出"
                              onClick={() => {
                                navigator.clipboard?.writeText(
                                  [res.stdout, res.stderr].filter(Boolean).join("\n")
                                );
                                onNotify("ok", "已复制输出结果");
                              }}
                            >
                              <Copy size={11} />
                            </button>
                          )}
                        </div>

                        {res.table && res.table.columns.length > 0 && (
                          <ResultTable table={res.table} />
                        )}

                        {res.previewMarkdown && (
                          <SafeMarkdownPreview markdown={res.previewMarkdown} />
                        )}

                        {res.artifacts && res.artifacts.length > 0 && (
                          <div className="action-artifacts-list">
                            {res.artifacts.map((art, aIdx) => (
                              <div key={`${art.path}-${aIdx}`} className="artifact-row">
                                <File size={13} className="text-accent" />
                                <div className="artifact-info">
                                  <span className="artifact-label truncate">{art.label}</span>
                                  <span className="artifact-path mono truncate" title={art.path}>
                                    {art.path}
                                  </span>
                                </div>
                                <div className="btn-group">
                                  {onPreviewArtifact && (
                                    <button
                                      type="button"
                                      className="btn-ghost btn-xs"
                                      onClick={() => onPreviewArtifact(art)}
                                      title="在工作台只读预览"
                                    >
                                      <Eye size={12} /> 预览
                                    </button>
                                  )}
                                  <button
                                    type="button"
                                    className="btn-ghost btn-xs"
                                    onClick={() => api.openInFileManager(art.path)}
                                    title="在文件管理器中显示"
                                  >
                                    <FolderOpen size={12} /> 显示
                                  </button>
                                  <button
                                    type="button"
                                    className="icon-btn xs"
                                    onClick={() => {
                                      navigator.clipboard?.writeText(art.path);
                                      onNotify("ok", "已复制产物路径");
                                    }}
                                    title="复制路径"
                                  >
                                    <Copy size={11} />
                                  </button>
                                </div>
                              </div>
                            ))}
                          </div>
                        )}

                        {(res.stdout || res.stderr) && (
                          <pre className="action-output-pre mono">
                            {[res.stdout, res.stderr].filter(Boolean).join("\n")}
                          </pre>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        ))
      )}
    </div>
  );
};
