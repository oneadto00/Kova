import React, { useMemo, useRef, useState } from "react";
import { RefreshCw, Trash2, X } from "lucide-react";
import { useKovaStore } from "../state/store";

export const BottomDrawer: React.FC = () => {
  const {
    bottomDrawerOpen,
    setBottomDrawerOpen,
    bottomDrawerTab,
    setBottomDrawerTab,
    logs,
    clearLogs,
    auditRecords,
    refreshAudit,
    pipelineRuns,
  } = useKovaStore();

  const [height, setHeight] = useState(230);
  const [logFilter, setLogFilter] = useState("");
  const [levelFilter, setLevelFilter] = useState<string>("all");
  const draggingRef = useRef(false);

  const filteredLogs = useMemo(() => {
    const q = logFilter.trim().toLowerCase();
    return logs.filter((entry) => {
      if (levelFilter !== "all" && entry.level !== levelFilter) return false;
      if (q) {
        return (
          entry.source.toLowerCase().includes(q) ||
          entry.message.toLowerCase().includes(q)
        );
      }
      return true;
    });
  }, [logs, logFilter, levelFilter]);

  if (!bottomDrawerOpen) return null;

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    draggingRef.current = true;
    document.body.classList.add("is-resizing");
    const startY = e.clientY;
    const startH = height;

    const onMove = (ev: MouseEvent) => {
      if (!draggingRef.current) return;
      const next = Math.max(130, Math.min(520, startH + (startY - ev.clientY)));
      setHeight(next);
    };
    const onUp = () => {
      draggingRef.current = false;
      document.body.classList.remove("is-resizing");
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <section className="bottom-drawer" style={{ height }}>
      <div className="split-handle-h" onMouseDown={startResize} />
      <div className="bottom-drawer-bar">
        <div className="tab-strip">
          <button
            type="button"
            className={`tab-btn${bottomDrawerTab === "logs" ? " active" : ""}`}
            onClick={() => setBottomDrawerTab("logs")}
          >
            Live Logs ({logs.length})
          </button>
          <button
            type="button"
            className={`tab-btn${bottomDrawerTab === "audit" ? " active" : ""}`}
            onClick={() => {
              setBottomDrawerTab("audit");
              void refreshAudit();
            }}
          >
            Audit Log ({auditRecords.length})
          </button>
          <button
            type="button"
            className={`tab-btn${bottomDrawerTab === "activity" ? " active" : ""}`}
            onClick={() => setBottomDrawerTab("activity")}
          >
            Pipelines ({pipelineRuns.length})
          </button>
        </div>

        <div className="ir-toolbar-group">
          {bottomDrawerTab === "logs" && (
            <>
              <input
                type="text"
                className="input input-sm"
                style={{ width: 150, padding: "2px 7px" }}
                placeholder="Filter source/text…"
                value={logFilter}
                onChange={(e) => setLogFilter(e.target.value)}
              />
              <select
                className="select select-sm"
                style={{ width: 88, padding: "2px 6px" }}
                value={levelFilter}
                onChange={(e) => setLevelFilter(e.target.value)}
              >
                <option value="all">All</option>
                <option value="error">Error</option>
                <option value="warn">Warn</option>
                <option value="info">Info</option>
                <option value="debug">Debug</option>
              </select>
              <button type="button" className="btn btn-ghost btn-xs" onClick={clearLogs} title="Clear buffer">
                <Trash2 size={12} />
              </button>
            </>
          )}
          {bottomDrawerTab === "audit" && (
            <button
              type="button"
              className="btn btn-ghost btn-xs"
              onClick={() => void refreshAudit()}
              title="Refresh audit log"
            >
              <RefreshCw size={12} />
            </button>
          )}
          <button
            type="button"
            className="btn btn-ghost btn-xs"
            onClick={() => setBottomDrawerOpen(false)}
            title="Collapse drawer (⌘J)"
          >
            <X size={13} />
          </button>
        </div>
      </div>

      <div style={{ flex: 1, minHeight: 0, overflow: "auto", background: "var(--bg-inset)", padding: 8 }}>
        {bottomDrawerTab === "logs" && (
          <div className="mono" style={{ fontSize: 11.5, lineHeight: 1.55 }}>
            {filteredLogs.length === 0 ? (
              <div style={{ color: "var(--text-muted)", padding: 8 }}>No log events yet.</div>
            ) : (
              filteredLogs.map((entry) => {
                const color =
                  entry.level === "error"
                    ? "var(--err)"
                    : entry.level === "warn"
                      ? "var(--warn)"
                      : "var(--text-secondary)";
                return (
                  <div key={entry.seq} style={{ display: "flex", gap: 8 }}>
                    <span style={{ color: "var(--text-muted)", flexShrink: 0 }}>
                      #{entry.seq} {new Date(entry.timestampMs).toLocaleTimeString()}
                    </span>
                    <span style={{ color: "var(--accent)", flexShrink: 0 }}>[{entry.source}]</span>
                    <span style={{ color, whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
                      {entry.message}
                    </span>
                  </div>
                );
              })
            )}
          </div>
        )}

        {bottomDrawerTab === "audit" && (
          <table style={{ width: "100%", borderCollapse: "collapse", fontSize: 11.5 }}>
            <thead>
              <tr style={{ textAlign: "left", color: "var(--text-muted)" }}>
                <th style={{ padding: "4px 6px" }}>Time</th>
                <th style={{ padding: "4px 6px" }}>Client</th>
                <th style={{ padding: "4px 6px" }}>Action</th>
                <th style={{ padding: "4px 6px" }}>Target</th>
                <th style={{ padding: "4px 6px" }}>Env</th>
                <th style={{ padding: "4px 6px" }}>Risk</th>
                <th style={{ padding: "4px 6px" }}>Status</th>
                <th style={{ padding: "4px 6px" }}>Details</th>
              </tr>
            </thead>
            <tbody>
              {auditRecords.map((rec) => (
                <tr key={rec.opId} style={{ borderTop: "1px solid var(--border-subtle)" }}>
                  <td className="mono" style={{ padding: "4px 6px", color: "var(--text-muted)" }}>
                    {new Date(rec.timestampMs).toLocaleTimeString()}
                  </td>
                  <td style={{ padding: "4px 6px" }}>{rec.clientKind}</td>
                  <td className="mono" style={{ padding: "4px 6px" }}>{rec.action}</td>
                  <td className="mono" style={{ padding: "4px 6px" }}>{rec.target}</td>
                  <td style={{ padding: "4px 6px" }}>
                    <span className={`badge badge-env-${rec.envTier}`}>{rec.envTier}</span>
                  </td>
                  <td style={{ padding: "4px 6px" }}>
                    <span
                      className={`badge ${
                        rec.risk === "destructive"
                          ? "badge-err"
                          : rec.risk === "mutate"
                            ? "badge-warn"
                            : ""
                      }`}
                    >
                      {rec.risk}
                    </span>
                  </td>
                  <td style={{ padding: "4px 6px" }}>
                    <span
                      className={`badge ${
                        rec.status === "ok" || rec.status === "verified"
                          ? "badge-ok"
                          : rec.status === "denied" || rec.status === "failed"
                            ? "badge-err"
                            : "badge-warn"
                      }`}
                    >
                      {rec.status}
                    </span>
                  </td>
                  <td
                    className="mono"
                    style={{
                      padding: "4px 6px",
                      color: "var(--text-secondary)",
                      maxWidth: 260,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                    title={rec.details ?? ""}
                  >
                    {rec.details ?? "—"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}

        {bottomDrawerTab === "activity" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            {pipelineRuns.length === 0 ? (
              <div style={{ color: "var(--text-muted)", padding: 8 }}>No pipeline runs recorded.</div>
            ) : (
              pipelineRuns.map((run) => (
                <div
                  key={run.runId}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    padding: "6px 10px",
                    borderRadius: 6,
                    background: "var(--bg-surface)",
                    border: "1px solid var(--border-subtle)",
                  }}
                >
                  <span className="mono">
                    {run.specId} ({run.runId.slice(0, 10)})
                  </span>
                  <div className="ir-toolbar-group">
                    <span className="badge">{run.steps.length} step(s)</span>
                    <span
                      className={`badge ${
                        run.status === "succeeded"
                          ? "badge-ok"
                          : run.status === "failed"
                            ? "badge-err"
                            : "badge-info"
                      }`}
                    >
                      {run.status}
                    </span>
                  </div>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </section>
  );
};
