import React, { useEffect, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, Eraser, Filter, Search, X } from "lucide-react";
import * as api from "../api/kova";
import type { ServiceInfo, ServiceLogEntry } from "../types/kova";

interface ServiceLogsPanelProps {
  projectId?: string | null;
  services: ServiceInfo[];
  initialServiceId?: string | null;
  onJumpToFile: (filePath: string, line?: number) => void;
}

const ERR_WARN_RE = /\b(error|err|fatal|panic|exception|traceback|warn|warning|failed)\b/i;
const INLINE_FILE_RE =
  /((?:[A-Za-z]:[\\/]|[./]|[\w.-]+[\\/])?[\w./\\-]+\.(?:rs|ts|tsx|js|jsx|py|go|java|c|cpp|h|hpp)):(\d+)/;

export const ServiceLogsPanel: React.FC<ServiceLogsPanelProps> = ({
  projectId,
  services,
  initialServiceId,
  onJumpToFile,
}) => {
  const [selectedService, setSelectedService] = useState<string>(initialServiceId || "all");
  const [onlyWarnErr, setOnlyWarnErr] = useState(false);
  const [query, setQuery] = useState("");
  const [autoScroll, setAutoScroll] = useState(true);
  const [entries, setEntries] = useState<ServiceLogEntry[]>([]);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (initialServiceId) {
      setSelectedService(initialServiceId);
    }
  }, [initialServiceId]);

  // Hydrate recent logs for active project's services
  useEffect(() => {
    if (!projectId || services.length === 0) {
      setEntries([]);
      return;
    }
    let active = true;
    const targets =
      selectedService === "all"
        ? services.map((s) => s.definition.id)
        : [selectedService];

    Promise.all(
      targets.map((sid) => api.serviceLogs(projectId, sid, 200).catch(() => [] as ServiceLogEntry[]))
    ).then((chunks) => {
      if (!active) return;
      const merged = chunks
        .flat()
        .sort((a, b) => a.timestamp.localeCompare(b.timestamp))
        .slice(-1500);
      setEntries(merged);
    });
    return () => {
      active = false;
    };
  }, [projectId, services, selectedService]);

  // Subscribe live ServiceLog events
  useEffect(() => {
    if (!projectId) return;
    let unlisten: (() => void) | null = null;
    api
      .subscribeKernelEvents((ev) => {
        if (ev.type === "serviceLog" && ev.projectId === projectId) {
          setEntries((prev) => {
            const next = [
              ...prev,
              {
                serviceId: ev.serviceId,
                stream: ev.stream,
                line: ev.line,
                timestamp: ev.timestamp,
              },
            ];
            return next.length > 2000 ? next.slice(-1500) : next;
          });
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
    };
  }, [projectId]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return entries.filter((e) => {
      if (selectedService !== "all" && e.serviceId !== selectedService) return false;
      if (onlyWarnErr && e.stream !== "stderr" && !ERR_WARN_RE.test(e.line)) return false;
      if (q && !e.line.toLowerCase().includes(q) && !e.serviceId.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [entries, selectedService, onlyWarnErr, query]);

  useEffect(() => {
    if (autoScroll && scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [filtered.length, autoScroll]);

  const serviceNameMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of services) {
      map.set(s.definition.id, s.definition.name);
    }
    return map;
  }, [services]);

  if (!projectId) {
    return (
      <div className="empty-hint" style={{ padding: "28px 16px" }}>
        服务日志在项目工作台模式下可用；打开一个项目后可在此聚合查看各服务实时输出。
      </div>
    );
  }

  return (
    <div className="svclogs-panel">
      <div className="problems-toolbar">
        <div className="btn-group">
          <select
            className="term-shell-select"
            value={selectedService}
            onChange={(e) => setSelectedService(e.target.value)}
          >
            <option value="all">全部服务 ({services.length})</option>
            {services.map((s) => (
              <option key={s.definition.id} value={s.definition.id}>
                {s.definition.name} ({s.status})
              </option>
            ))}
          </select>

          <button
            className={`pill-filter err ${onlyWarnErr ? "active" : ""}`}
            onClick={() => setOnlyWarnErr((v) => !v)}
            title="仅显示 stderr 或包含 ERROR/WARN 的日志行"
          >
            <Filter size={11} /> 仅看 ERROR/WARN
          </button>

          <button
            className={`pill-filter ${autoScroll ? "active" : ""}`}
            onClick={() => setAutoScroll((v) => !v)}
            title="自动滚动到底部"
          >
            <ArrowDownToLine size={11} /> 自动滚屏
          </button>
        </div>

        <div className="btn-group">
          <div className="sidebar-search" style={{ width: 200 }}>
            <Search size={11} className="text-muted" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="过滤服务日志..."
            />
            {query && (
              <button className="icon-btn xs" onClick={() => setQuery("")}>
                <X size={10} />
              </button>
            )}
          </div>
          <button
            className="btn-ghost btn-xs"
            onClick={() => setEntries([])}
            title="清空当前视图日志"
          >
            <Eraser size={11} /> 清屏
          </button>
        </div>
      </div>

      <div ref={scrollRef} className="svclogs-stream mono">
        {filtered.length === 0 ? (
          <div className="empty-hint" style={{ padding: "24px 12px" }}>
            暂无匹配的服务日志输出；启动项目服务后将在此实时聚合流式输出。
          </div>
        ) : (
          filtered.map((entry, idx) => {
            const match = INLINE_FILE_RE.exec(entry.line);
            const isErr = entry.stream === "stderr" || ERR_WARN_RE.test(entry.line);
            const timeShort = entry.timestamp.slice(11, 19);
            return (
              <div
                key={`${entry.timestamp}-${idx}`}
                className={`svclog-line ${isErr ? "is-err" : ""}`}
              >
                <span className="svclog-ts">{timeShort}</span>
                <span className="svclog-tag" title={entry.serviceId}>
                  {serviceNameMap.get(entry.serviceId) ?? entry.serviceId}
                </span>
                <span className="svclog-text">
                  {entry.line}
                  {match && (
                    <button
                      className="svclog-jump"
                      onClick={() => onJumpToFile(match[1], parseInt(match[2], 10))}
                      title={`在只读预览区定位 ${match[1]}:${match[2]}`}
                    >
                      ↗ {match[1]}:{match[2]}
                    </button>
                  )}
                </span>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};
