import React, { useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Copy,
  Loader2,
  Square,
  Terminal,
  XCircle,
} from "lucide-react";
import type { TaskRunRecord } from "../types/kova";

interface ActivityPanelContentProps {
  runs: TaskRunRecord[];
  liveOutputs: Record<string, string[]>;
  onCancel: (runId: string) => void;
}

export const ActivityPanelContent: React.FC<ActivityPanelContentProps> = ({
  runs,
  liveOutputs,
  onCancel,
}) => {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const runningRuns = runs.filter((r) => r.status === "running");
  const latest = runs[0] ?? null;
  const activeRun =
    runs.find((r) => r.runId === selectedId) ?? runningRuns[0] ?? latest;

  const liveLines = activeRun ? liveOutputs[activeRun.runId] : undefined;
  const outputText =
    liveLines && liveLines.length > 0
      ? liveLines.join("\n")
      : activeRun?.outputTail || "";

  const statusIcon = (status: TaskRunRecord["status"]) => {
    if (status === "running") return <Loader2 size={13} className="spin text-accent" />;
    if (status === "succeeded") return <CheckCircle2 size={13} className="text-success" />;
    return <XCircle size={13} className="text-danger" />;
  };

  return (
    <div className="activity-content">
      <div className="activity-list">
        {runs.length === 0 ? (
          <div className="empty-hint">暂无内核执行记录</div>
        ) : (
          runs.map((run) => (
            <button
              key={run.runId}
              className={`activity-row ${activeRun?.runId === run.runId ? "selected" : ""}`}
              onClick={() => setSelectedId(run.runId)}
            >
              <div className="activity-row-top">
                {statusIcon(run.status)}
                <span className="activity-row-title truncate">{run.title}</span>
                <span className="text-muted mono">{run.durationMs}ms</span>
              </div>
              <div className="activity-row-cmd mono truncate">{run.commandDisplay}</div>
            </button>
          ))
        )}
      </div>

      <div className="activity-detail">
        {activeRun ? (
          <>
            <div className="activity-detail-head">
              <div className="mono truncate" title={activeRun.commandDisplay}>
                $ {activeRun.commandDisplay}
              </div>
              <div className="activity-detail-actions">
                {activeRun.status === "running" && (
                  <button
                    className="btn-ghost btn-xs danger"
                    onClick={() => onCancel(activeRun.runId)}
                  >
                    <Square size={11} /> 停止
                  </button>
                )}
                <button
                  className="btn-ghost btn-xs"
                  onClick={() => navigator.clipboard?.writeText(activeRun.commandDisplay)}
                >
                  <Copy size={11} /> 复制命令
                </button>
              </div>
            </div>
            <pre className="activity-output mono">
              {outputText || (activeRun.status === "running" ? "正在执行..." : "(无输出)")}
            </pre>
          </>
        ) : (
          <div className="empty-hint">选择左侧记录以查看完整输出</div>
        )}
      </div>
    </div>
  );
};

interface ActivityDrawerProps {
  runs: TaskRunRecord[];
  liveOutputs: Record<string, string[]>;
  expanded: boolean;
  onToggle: () => void;
  onCancel: (runId: string) => void;
}

export const ActivityDrawer: React.FC<ActivityDrawerProps> = ({
  runs,
  liveOutputs,
  expanded,
  onToggle,
  onCancel,
}) => {
  const runningRuns = runs.filter((r) => r.status === "running");
  const latest = runs[0] ?? null;

  const statusIcon = (status: TaskRunRecord["status"]) => {
    if (status === "running") return <Loader2 size={13} className="spin text-accent" />;
    if (status === "succeeded") return <CheckCircle2 size={13} className="text-success" />;
    return <XCircle size={13} className="text-danger" />;
  };

  return (
    <div className={`activity-drawer ${expanded ? "expanded" : "collapsed"}`}>
      <div className="activity-bar" onClick={onToggle}>
        <div className="activity-bar-left">
          <Terminal size={13} className="text-muted" />
          <span className="activity-bar-title">执行记录</span>
          {runningRuns.length > 0 ? (
            <span className="activity-live-pill">
              <Loader2 size={12} className="spin" />
              {runningRuns[0].title}
            </span>
          ) : latest ? (
            <span className="activity-last-summary">
              {statusIcon(latest.status)}
              <span className="truncate">{latest.title}</span>
              <span className="text-muted mono">{latest.durationMs}ms</span>
            </span>
          ) : (
            <span className="text-muted">就绪</span>
          )}
        </div>
        <div className="activity-bar-right">
          {runningRuns.length > 0 && (
            <button
              className="btn-ghost btn-xs danger"
              onClick={(e) => {
                e.stopPropagation();
                onCancel(runningRuns[0].runId);
              }}
            >
              <Square size={11} /> 停止
            </button>
          )}
          <span className="text-muted">{runs.length} 条</span>
          {expanded ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
        </div>
      </div>

      {expanded && (
        <ActivityPanelContent runs={runs} liveOutputs={liveOutputs} onCancel={onCancel} />
      )}
    </div>
  );
};
