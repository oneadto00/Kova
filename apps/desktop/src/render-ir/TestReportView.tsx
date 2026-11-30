import React, { useMemo, useState } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  FlaskConical,
  MinusCircle,
  RotateCcw,
  XCircle,
} from "lucide-react";
import type { TestCaseStatus, TestReport } from "../types/protocol";
import { nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";

export interface TestReportViewProps {
  report: TestReport;
  onRerunFailed?: (checkId: string) => void;
  onOpenInIde?: (filePath: string, line?: number, col?: number) => void;
}

export const TestReportView: React.FC<TestReportViewProps> = ({
  report,
  onRerunFailed,
  onOpenInIde,
}) => {
  const { t } = useI18n();
  const [statusFilter, setStatusFilter] = useState<"all" | TestCaseStatus>("all");
  const [search, setSearch] = useState("");
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  const total = report.passed + report.failed + report.skipped;
  const passPct = total > 0 ? (report.passed / total) * 100 : 0;
  const failPct = total > 0 ? (report.failed / total) * 100 : 0;

  const filteredCases = useMemo(() => {
    const q = search.trim().toLowerCase();
    return report.cases.filter((c) => {
      if (statusFilter !== "all" && c.status !== statusFilter) return false;
      if (q) {
        const hay = `${c.suite ?? ""} ${c.name} ${c.message ?? ""} ${c.filePath ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [report.cases, statusFilter, search]);

  const openLocation = (filePath: string, line?: number, col?: number) => {
    if (onOpenInIde) {
      onOpenInIde(filePath, line, col);
    } else {
      void nativeBridge.openInIde(filePath, line, col);
    }
  };

  return (
    <div className="ir-container" data-testid="ir-test-report">
      <div className="ir-toolbar">
        <div className="ir-toolbar-group">
          <FlaskConical size={14} />
          <span style={{ fontWeight: 600 }}>{report.checkId}</span>
          <span className="badge badge-ok">{t("ir.test.passedBadge", { count: report.passed })}</span>
          <span className={`badge ${report.failed > 0 ? "badge-err" : ""}`}>
            {t("ir.test.failedBadge", { count: report.failed })}
          </span>
          {report.skipped > 0 && (
            <span className="badge">{t("ir.test.skippedBadge", { count: report.skipped })}</span>
          )}
          <span className="badge mono">{report.durationMs} ms</span>
        </div>

        <div className="ir-toolbar-group">
          <input
            type="text"
            className="input input-sm"
            style={{ width: 150 }}
            placeholder={t("ir.test.filterPlaceholder")}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <div className="tab-strip">
            {(
              [
                ["all", t("ir.test.tabAll")],
                ["failed", t("ir.test.tabFailed")],
                ["passed", t("ir.test.tabPassed")],
                ["skipped", t("ir.test.tabSkipped")],
              ] as const
            ).map(([tab, label]) => (
              <button
                key={tab}
                type="button"
                className={`tab-btn${statusFilter === tab ? " active" : ""}`}
                onClick={() => setStatusFilter(tab)}
              >
                {label}
              </button>
            ))}
          </div>
          {report.failed > 0 && onRerunFailed && (
            <button
              type="button"
              className="btn btn-xs btn-primary"
              onClick={() => onRerunFailed(report.checkId)}
            >
              <RotateCcw size={12} />
              {t("ir.test.rerunFailed")}
            </button>
          )}
        </div>
      </div>

      {/* Pass/Fail Summary Bar */}
      <div style={{ height: 4, display: "flex", background: "var(--bg-inset)" }}>
        <div style={{ width: `${passPct}%`, background: "var(--ok)" }} />
        <div style={{ width: `${failPct}%`, background: "var(--err)" }} />
      </div>

      <div style={{ maxHeight: 420, overflow: "auto", padding: 8, background: "var(--bg-inset)" }}>
        {filteredCases.length === 0 ? (
          <div className="empty-state" style={{ padding: 20 }}>
            {t("ir.test.noCases")}
          </div>
        ) : (
          filteredCases.map((tc) => {
            const isOpen = Boolean(expanded[tc.id] ?? tc.status === "failed");
            const hasDetails = Boolean(tc.message || tc.stackTrace || tc.filePath);
            return (
              <div
                key={tc.id}
                style={{
                  border: "1px solid var(--border-subtle)",
                  borderRadius: 6,
                  marginBottom: 6,
                  background: "var(--bg-surface)",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    padding: "6px 10px",
                    cursor: hasDetails ? "pointer" : "default",
                  }}
                  onClick={() =>
                    hasDetails && setExpanded((prev) => ({ ...prev, [tc.id]: !isOpen }))
                  }
                >
                  <div className="ir-toolbar-group" style={{ flex: 1 }}>
                    {hasDetails ? (
                      isOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />
                    ) : (
                      <span style={{ width: 13 }} />
                    )}
                    {tc.status === "passed" ? (
                      <CheckCircle2 size={14} style={{ color: "var(--ok)", flexShrink: 0 }} />
                    ) : tc.status === "failed" ? (
                      <XCircle size={14} style={{ color: "var(--err)", flexShrink: 0 }} />
                    ) : (
                      <MinusCircle size={14} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                    )}
                    {tc.suite && (
                      <span style={{ color: "var(--text-muted)", fontSize: 11.5 }}>{tc.suite} /</span>
                    )}
                    <span style={{ fontWeight: 500 }}>{tc.name}</span>
                  </div>
                  <div className="ir-toolbar-group">
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {tc.durationMs} ms
                    </span>
                    {tc.filePath && (
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={(e) => {
                          e.stopPropagation();
                          openLocation(tc.filePath!, tc.line, tc.col);
                        }}
                      >
                        <ExternalLink size={11} />
                        {tc.filePath.split("/").pop()}
                        {tc.line ? `:${tc.line}` : ""}
                      </button>
                    )}
                  </div>
                </div>

                {hasDetails && isOpen && (
                  <div
                    style={{
                      padding: "8px 12px",
                      borderTop: "1px solid var(--border-subtle)",
                      background: "var(--bg-inset)",
                    }}
                  >
                    {tc.message && (
                      <div style={{ color: "var(--err)", fontWeight: 500, marginBottom: 6 }}>
                        {tc.message}
                      </div>
                    )}
                    {tc.stackTrace && (
                      <pre
                        className="mono"
                        style={{
                          margin: 0,
                          fontSize: 11.5,
                          color: "var(--text-secondary)",
                          whiteSpace: "pre-wrap",
                          wordBreak: "break-word",
                        }}
                      >
                        {tc.stackTrace}
                      </pre>
                    )}
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};
