import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  AlertTriangle,
  ExternalLink,
  FileCode,
  Search,
  Trash2,
  X,
} from "lucide-react";
import * as api from "../api/kova";
import type { DiagnosticItem, DiagnosticSeverity } from "../types/kova";

interface ProblemsPanelProps {
  projectId?: string | null;
  projectRoot?: string | null;
  diagnosticsTick: number;
  onJumpToFile: (filePath: string, line?: number) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

function resolveFullPath(filePath: string, projectRoot?: string | null): string {
  if (!projectRoot) return filePath;
  if (filePath.startsWith("/") || /^[A-Za-z]:[\\/]/.test(filePath)) return filePath;
  const base = projectRoot.replace(/[\\/]+$/, "");
  const rel = filePath.replace(/^\.[\\/]/, "");
  return `${base}/${rel}`;
}

export const ProblemsPanel: React.FC<ProblemsPanelProps> = ({
  projectId,
  projectRoot,
  diagnosticsTick,
  onJumpToFile,
  onNotify,
}) => {
  const [items, setItems] = useState<DiagnosticItem[]>([]);
  const [sourceFilter, setSourceFilter] = useState<string>("all");
  const [severityFilter, setSeverityFilter] = useState<"all" | DiagnosticSeverity>("all");
  const [query, setQuery] = useState("");
  const [expandedId, setExpandedId] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const list = await api.listDiagnostics({
        projectId: projectId ?? null,
        limit: 200,
      });
      setItems(list);
    } catch {
      // ignore
    }
  }, [projectId]);

  useEffect(() => {
    load();
  }, [load, diagnosticsTick]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return items.filter((d) => {
      if (sourceFilter !== "all" && d.source !== sourceFilter) return false;
      if (severityFilter !== "all" && d.severity !== severityFilter) return false;
      if (!q) return true;
      return (
        d.message.toLowerCase().includes(q) ||
        (d.filePath ?? "").toLowerCase().includes(q) ||
        (d.serviceId ?? "").toLowerCase().includes(q)
      );
    });
  }, [items, sourceFilter, severityFilter, query]);

  const errorCount = useMemo(
    () => items.filter((d) => d.severity === "error").length,
    [items]
  );
  const warnCount = useMemo(
    () => items.filter((d) => d.severity === "warning").length,
    [items]
  );

  const handleClear = async () => {
    try {
      await api.clearDiagnostics(projectId ?? null);
      setItems([]);
    } catch (err) {
      onNotify("error", api.parseError(err));
    }
  };

  return (
    <div className="problems-panel">
      <div className="problems-toolbar">
        <div className="btn-group">
          <button
            className={`pill-filter ${severityFilter === "all" ? "active" : ""}`}
            onClick={() => setSeverityFilter("all")}
          >
            全部 ({items.length})
          </button>
          <button
            className={`pill-filter err ${severityFilter === "error" ? "active" : ""}`}
            onClick={() => setSeverityFilter("error")}
          >
            <AlertCircle size={11} /> 错误 ({errorCount})
          </button>
          <button
            className={`pill-filter warn ${severityFilter === "warning" ? "active" : ""}`}
            onClick={() => setSeverityFilter("warning")}
          >
            <AlertTriangle size={11} /> 警告 ({warnCount})
          </button>

          <select
            className="term-shell-select"
            value={sourceFilter}
            onChange={(e) => setSourceFilter(e.target.value)}
            title="按报错来源筛选"
          >
            <option value="all">全部来源</option>
            <option value="service">托管服务</option>
            <option value="task">构建任务</option>
            <option value="terminal">内置终端</option>
          </select>
        </div>

        <div className="btn-group">
          <div className="sidebar-search" style={{ width: 200 }}>
            <Search size={11} className="text-muted" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="筛选文件或错误内容..."
            />
            {query && (
              <button className="icon-btn xs" onClick={() => setQuery("")}>
                <X size={10} />
              </button>
            )}
          </div>
          <button
            className="btn-ghost btn-xs"
            disabled={items.length === 0}
            onClick={handleClear}
            title="清空诊断列表"
          >
            <Trash2 size={11} /> 清空
          </button>
        </div>
      </div>

      <div className="problems-list">
        {filtered.length === 0 ? (
          <div className="empty-hint" style={{ padding: "28px 16px" }}>
            {items.length === 0
              ? "当前无报错或警告（服务、构建任务与终端中的编译/运行报错会自动抽取去重并显示在此）"
              : "没有符合当前筛选条件的诊断项"}
          </div>
        ) : (
          filtered.map((item) => {
            const isExpanded = expandedId === item.id;
            return (
              <div key={item.id} className={`problem-row ${item.severity}`}>
                <div
                  className="problem-row-main"
                  onClick={() => {
                    if (item.filePath) {
                      onJumpToFile(item.filePath, item.line ?? undefined);
                    } else {
                      setExpandedId(isExpanded ? null : item.id);
                    }
                  }}
                >
                  {item.severity === "error" ? (
                    <AlertCircle size={13} className="text-danger" style={{ flexShrink: 0 }} />
                  ) : (
                    <AlertTriangle size={13} className="text-warn" style={{ flexShrink: 0 }} />
                  )}

                  <span className="problem-msg flex-1 truncate" title={item.message}>
                    {item.message}
                  </span>

                  {item.count > 1 && (
                    <span className="pill-code mono" title="指纹去重累计出现次数">
                      ×{item.count}
                    </span>
                  )}

                  <span className="pill-code mono">{item.source}</span>

                  {item.filePath && (
                    <span className="problem-loc mono" title={item.filePath}>
                      <FileCode size={11} />
                      {item.filePath}
                      {item.line ? `:${item.line}` : ""}
                      {item.col ? `:${item.col}` : ""}
                    </span>
                  )}

                  <button
                    className="btn-ghost btn-xs"
                    onClick={(e) => {
                      e.stopPropagation();
                      setExpandedId(isExpanded ? null : item.id);
                    }}
                  >
                    {isExpanded ? "收起" : "详情"}
                  </button>

                  {item.filePath && (
                    <button
                      className="icon-btn xs"
                      title="用外部软件打开并定位行号"
                      onClick={(e) => {
                        e.stopPropagation();
                        const full = resolveFullPath(item.filePath!, projectRoot);
                        api
                          .openInExternalApp(full, item.line ?? undefined)
                          .catch((err) => onNotify("error", api.parseError(err)));
                      }}
                    >
                      <ExternalLink size={12} />
                    </button>
                  )}
                </div>

                {isExpanded && item.rawSnippet && (
                  <pre className="problem-snippet mono">{item.rawSnippet}</pre>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};
