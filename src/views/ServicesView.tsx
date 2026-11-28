import React, { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Box,
  Database,
  Globe,
  Hammer,
  Loader2,
  Play,
  PlayCircle,
  RefreshCw,
  RotateCw,
  ScrollText,
  Search,
  Server,
  ShieldAlert,
  Square,
  StopCircle,
  Trash2,
} from "lucide-react";
import * as api from "../api/kova";
import type { PortOwnerInfo, ServiceInfo, ServiceLogEntry } from "../types/kova";

interface ServicesViewProps {
  projectId: string;
  projectName: string;
  services: ServiceInfo[];
  onServicesChange: (next: ServiceInfo[]) => void;
  onOpenLogsPanel: (serviceId: string) => void;
  onJumpToFile: (filePath: string, line?: number) => void;
  onNotify: (kind: "ok" | "error", text: string) => void;
}

const KIND_META: Record<string, { label: string; order: number }> = {
  frontend: { label: "前端服务", order: 1 },
  backend: { label: "后端服务", order: 2 },
  database: { label: "数据库与缓存", order: 3 },
  docker: { label: "Docker 容器服务", order: 4 },
  worker: { label: "后台 Worker", order: 5 },
  build: { label: "构建与测试命令（按需触发）", order: 6 },
};

function kindIcon(kind: string) {
  switch (kind) {
    case "frontend":
      return <Globe size={14} className="text-accent" />;
    case "database":
      return <Database size={14} className="text-purple" />;
    case "docker":
      return <Box size={14} className="text-accent" />;
    case "build":
      return <Hammer size={14} className="text-muted" />;
    default:
      return <Server size={14} className="text-success" />;
  }
}

function statusLabel(status: ServiceInfo["status"]): string {
  switch (status) {
    case "running":
      return "运行中";
    case "starting":
      return "启动中";
    case "stopping":
      return "停止中";
    case "failed":
      return "失败";
    default:
      return "已停止";
  }
}

function healthLabel(health: ServiceInfo["health"]): string {
  switch (health) {
    case "passing":
      return "健康 Passing";
    case "failing":
      return "异常 Failing";
    default:
      return "未探测";
  }
}

export const ServicesView: React.FC<ServicesViewProps> = ({
  projectId,
  projectName,
  services,
  onServicesChange,
  onOpenLogsPanel,
  onNotify,
}) => {
  const [loading, setLoading] = useState(false);
  const [busyIds, setBusyIds] = useState<Record<string, boolean>>({});
  const [bulkBusy, setBulkBusy] = useState(false);
  const [selectedLogSvc, setSelectedLogSvc] = useState<string | null>(null);
  const [inlineLogs, setInlineLogs] = useState<ServiceLogEntry[]>([]);
  const [confirmKill, setConfirmKill] = useState<PortOwnerInfo | null>(null);
  const [portQuery, setPortQuery] = useState("");
  const [portProbeResult, setPortProbeResult] = useState<PortOwnerInfo[] | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const list = await api.serviceList(projectId);
      onServicesChange(list);
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setLoading(false);
    }
  }, [projectId, onServicesChange, onNotify]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  useEffect(() => {
    if (!selectedLogSvc) {
      setInlineLogs([]);
      return;
    }
    let active = true;
    api
      .serviceLogs(projectId, selectedLogSvc, 200)
      .then((list) => {
        if (active) setInlineLogs(list);
      })
      .catch(() => {});

    let unlisten: (() => void) | null = null;
    api
      .subscribeKernelEvents((ev) => {
        if (
          ev.type === "serviceLog" &&
          ev.projectId === projectId &&
          ev.serviceId === selectedLogSvc
        ) {
          setInlineLogs((prev) => [
            ...prev.slice(-300),
            {
              serviceId: ev.serviceId,
              stream: ev.stream,
              line: ev.line,
              timestamp: ev.timestamp,
            },
          ]);
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, [projectId, selectedLogSvc]);

  const grouped = useMemo(() => {
    const map = new Map<string, ServiceInfo[]>();
    for (const s of services) {
      const k = s.definition.kind || "backend";
      const list = map.get(k) ?? [];
      list.push(s);
      map.set(k, list);
    }
    return Array.from(map.entries()).sort(
      (a, b) => (KIND_META[a[0]]?.order ?? 99) - (KIND_META[b[0]]?.order ?? 99)
    );
  }, [services]);

  const runningCount = useMemo(
    () => services.filter((s) => s.status === "running" || s.status === "starting").length,
    [services]
  );

  const runAction = async (
    serviceId: string,
    fn: () => Promise<ServiceInfo>,
    okMsg: string
  ) => {
    setBusyIds((p) => ({ ...p, [serviceId]: true }));
    try {
      const updated = await fn();
      onServicesChange(
        services.map((s) => (s.definition.id === updated.definition.id ? updated : s))
      );
      onNotify("ok", okMsg);
    } catch (err) {
      onNotify("error", api.parseError(err));
      refresh();
    } finally {
      setBusyIds((p) => ({ ...p, [serviceId]: false }));
    }
  };

  const handleStartAll = async () => {
    setBulkBusy(true);
    try {
      await api.serviceStartAll(projectId);
      onNotify("ok", "已按依赖拓扑启动可运行服务");
      await refresh();
    } catch (err) {
      onNotify("error", api.parseError(err));
      await refresh();
    } finally {
      setBulkBusy(false);
    }
  };

  const handleStopAll = async () => {
    setBulkBusy(true);
    try {
      await api.serviceStopAll(projectId);
      onNotify("ok", "已逆序停止全部托管服务");
      await refresh();
    } catch (err) {
      onNotify("error", api.parseError(err));
    } finally {
      setBulkBusy(false);
    }
  };

  const handleProbePort = async () => {
    const num = parseInt(portQuery.trim(), 10);
    if (!Number.isFinite(num) || num <= 0 || num > 65535) {
      onNotify("error", "请输入合法的 TCP 端口号 (1–65535)");
      return;
    }
    try {
      const owners = await api.inspectPort(num);
      setPortProbeResult(owners);
      if (owners.length === 0) {
        onNotify("ok", `端口 ${num} 当前空闲`);
      }
    } catch (err) {
      onNotify("error", api.parseError(err));
    }
  };

  const handleConfirmedKill = async () => {
    if (!confirmKill) return;
    try {
      await api.killPortOwner(confirmKill.pid);
      onNotify("ok", `已释放端口 ${confirmKill.port}（终止 PID ${confirmKill.pid}）`);
      setConfirmKill(null);
      setPortProbeResult(null);
      await refresh();
    } catch (err) {
      onNotify("error", api.parseError(err));
    }
  };

  return (
    <div className="page-scroll services-view">
      <div className="page-header">
        <div>
          <div className="btn-group" style={{ marginBottom: 4 }}>
            <Server size={18} className="text-accent" />
            <h2 style={{ margin: 0 }}>服务编排与端口守卫</h2>
            <span className="pill-code mono">
              {runningCount}/{services.length} 运行中
            </span>
          </div>
          <p className="text-muted" style={{ margin: 0 }}>
            项目 {projectName} · 被动只读 DNA 发现（不自动执行仓库脚本），支持依赖拓扑启停、健康探针与端口冲突守卫。
          </p>
        </div>

        <div className="btn-group">
          <button
            className="btn-primary btn-sm"
            disabled={bulkBusy || services.length === 0}
            onClick={handleStartAll}
          >
            {bulkBusy ? <Loader2 size={13} className="spin" /> : <PlayCircle size={14} />}
            一键全启
          </button>
          <button
            className="btn-secondary btn-sm"
            disabled={bulkBusy || runningCount === 0}
            onClick={handleStopAll}
          >
            <StopCircle size={14} /> 一键全停
          </button>
          <button className="btn-ghost btn-sm" disabled={loading} onClick={refresh}>
            <RefreshCw size={13} className={loading ? "spin" : ""} /> 刷新
          </button>
        </div>
      </div>

      {/* Quick Port Guard Bar */}
      <div className="card-surface svc-port-guard-bar">
        <div className="btn-group">
          <ShieldAlert size={14} className="text-accent" />
          <strong>端口守卫探测</strong>
          <input
            type="text"
            className="svc-port-input mono"
            value={portQuery}
            onChange={(e) => setPortQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && handleProbePort()}
            placeholder="输入端口号，如 5173 / 8080"
          />
          <button className="btn-secondary btn-xs" onClick={handleProbePort}>
            <Search size={11} /> 检查占用
          </button>
        </div>

        {portProbeResult && (
          <div className="svc-port-probe-res">
            {portProbeResult.length === 0 ? (
              <span className="text-success mono" style={{ fontSize: 12 }}>
                ✓ 端口 {portQuery} 未被占用
              </span>
            ) : (
              portProbeResult.map((owner) => (
                <div key={`${owner.port}-${owner.pid}`} className="svc-conflict-pill">
                  <AlertTriangle size={12} className="text-warn" />
                  <span className="mono">
                    :{owner.port} → {owner.processName} (PID {owner.pid})
                  </span>
                  <button
                    className="btn-ghost btn-xs danger"
                    onClick={() => setConfirmKill(owner)}
                  >
                    <Trash2 size={11} /> 释放端口
                  </button>
                </div>
              ))
            )}
          </div>
        )}
      </div>

      {/* Confirmation dialog banner for killing port owner */}
      {confirmKill && (
        <div className="alert error svc-confirm-banner">
          <div className="btn-group">
            <AlertTriangle size={15} />
            <span>
              确认终止进程 <strong>{confirmKill.processName}</strong> (PID{" "}
              <code className="mono">{confirmKill.pid}</code>) 以释放端口{" "}
              <code className="mono">{confirmKill.port}</code>？此操作会立即向该进程发送终止信号。
            </span>
          </div>
          <div className="btn-group">
            <button className="btn-danger btn-xs" onClick={handleConfirmedKill}>
              确认释放端口
            </button>
            <button className="btn-secondary btn-xs" onClick={() => setConfirmKill(null)}>
              取消
            </button>
          </div>
        </div>
      )}

      {services.length === 0 ? (
        <div className="card-surface empty-hint" style={{ padding: 28 }}>
          未在当前项目目录中发现可托管的服务清单（支持 package.json / Cargo.toml / pyproject.toml /
          manage.py / pom.xml / build.gradle / go.mod / compose.yaml / Dockerfile / kova.services.json）。
        </div>
      ) : (
        grouped.map(([kind, list]) => (
          <section key={kind} className="action-section">
            <div className="section-label">
              {KIND_META[kind]?.label ?? kind} ({list.length})
            </div>
            <div className="svc-grid">
              {list.map((svc) => {
                const def = svc.definition;
                const isRunning = svc.status === "running" || svc.status === "starting";
                const isBusy = Boolean(busyIds[def.id]);
                return (
                  <div key={def.id} className={`card-surface svc-card status-${svc.status}`}>
                    <div className="svc-card-top">
                      <div className="btn-group" style={{ minWidth: 0 }}>
                        {kindIcon(def.kind)}
                        <strong className="truncate">{def.name}</strong>
                      </div>
                      <div className="btn-group">
                        <span
                          className={`svc-health-lamp health-${svc.health}`}
                          title={healthLabel(svc.health)}
                        />
                        <span className={`svc-status-badge status-${svc.status}`}>
                          {statusLabel(svc.status)}
                        </span>
                      </div>
                    </div>

                    <div className="svc-cmd mono truncate" title={`${def.command} ${def.args.join(" ")}`}>
                      $ {def.command} {def.args.join(" ")}
                    </div>

                    <div className="svc-meta-row">
                      <span className="pill-code mono">{def.source}</span>
                      {svc.pid && <span className="pill-code mono">PID {svc.pid}</span>}
                      {def.ports.map((p) => (
                        <span key={p} className="pill-code mono">
                          :{p}
                        </span>
                      ))}
                      {def.dependsOn.length > 0 && (
                        <span className="text-muted" style={{ fontSize: 11.5 }}>
                          依赖: {def.dependsOn.join(", ")}
                        </span>
                      )}
                    </div>

                    {svc.portConflicts.length > 0 && !isRunning && (
                      <div className="svc-conflict-box">
                        <AlertTriangle size={12} className="text-warn" />
                        <span className="mono flex-1">
                          端口 :{svc.portConflicts[0].port} 被 {svc.portConflicts[0].processName} (PID{" "}
                          {svc.portConflicts[0].pid}) 占用
                        </span>
                        <button
                          className="btn-ghost btn-xs danger"
                          onClick={() => setConfirmKill(svc.portConflicts[0])}
                        >
                          释放
                        </button>
                      </div>
                    )}

                    {svc.lastError && svc.status === "failed" && (
                      <div className="svc-error-line">{svc.lastError}</div>
                    )}

                    <div className="svc-card-actions">
                      {!isRunning ? (
                        <button
                          className="btn-primary btn-xs"
                          disabled={isBusy}
                          onClick={() =>
                            runAction(
                              def.id,
                              () => api.serviceStart(projectId, def.id),
                              `已启动 ${def.name}`
                            )
                          }
                        >
                          {isBusy ? <Loader2 size={11} className="spin" /> : <Play size={11} />}
                          启动
                        </button>
                      ) : (
                        <>
                          <button
                            className="btn-danger btn-xs"
                            disabled={isBusy}
                            onClick={() =>
                              runAction(
                                def.id,
                                () => api.serviceStop(projectId, def.id),
                                `已停止 ${def.name}`
                              )
                            }
                          >
                            <Square size={11} /> 停止
                          </button>
                          <button
                            className="btn-secondary btn-xs"
                            disabled={isBusy}
                            onClick={() =>
                              runAction(
                                def.id,
                                () => api.serviceRestart(projectId, def.id),
                                `已重启 ${def.name}`
                              )
                            }
                          >
                            <RotateCw size={11} /> 重启
                          </button>
                        </>
                      )}

                      <button
                        className={`btn-ghost btn-xs ${selectedLogSvc === def.id ? "active-toggle" : ""}`}
                        onClick={() =>
                          setSelectedLogSvc((cur) => (cur === def.id ? null : def.id))
                        }
                      >
                        <ScrollText size={11} /> 实时日志
                      </button>

                      <button
                        className="btn-ghost btn-xs"
                        style={{ marginLeft: "auto" }}
                        onClick={() => onOpenLogsPanel(def.id)}
                      >
                        底部打开 ↗
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        ))
      )}

      {selectedLogSvc && (
        <section className="action-section">
          <div className="section-label">
            实时日志流 — {services.find((s) => s.definition.id === selectedLogSvc)?.definition.name ?? selectedLogSvc}
          </div>
          <div className="card-surface svc-inline-log mono">
            {inlineLogs.length === 0 ? (
              <div className="text-muted">暂无日志输出</div>
            ) : (
              inlineLogs.map((l, idx) => (
                <div key={idx} className={l.stream === "stderr" ? "text-danger" : ""}>
                  <span className="text-muted" style={{ marginRight: 8 }}>
                    {l.timestamp.slice(11, 19)}
                  </span>
                  {l.line}
                </div>
              ))
            )}
          </div>
        </section>
      )}
    </div>
  );
};
