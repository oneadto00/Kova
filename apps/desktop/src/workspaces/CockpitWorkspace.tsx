import React, { useState } from "react";
import {
  Activity,
  Bot,
  CheckCircle2,
  ClipboardCopy,
  Database,
  ExternalLink,
  Eye,
  Play,
  ShieldAlert,
  ShieldCheck,
  Stethoscope,
  Wrench,
} from "lucide-react";
import { kovaApi, KovaRpcError, nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";
import { useKovaStore } from "../state/store";
import type { DiagnosticItem, DoctorRunResp, RemediationPlan } from "../types/protocol";

export const CockpitWorkspace: React.FC = () => {
  const {
    activeScope,
    activeWorkspace,
    services,
    connections,
    diagnostics,
    recentChecks,
    preferredIde,
    syncSnapshot,
    setActiveTab,
    setMcpModalOpen,
    previewFileAtLocation,
    waitForApprovalDecision,
    pushToast,
  } = useKovaStore();
  const { t } = useI18n();

  const [doctor, setDoctor] = useState<DoctorRunResp | null>(null);
  const [runningDoctor, setRunningDoctor] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [logPasteOpen, setLogPasteOpen] = useState(false);
  const [logPasteText, setLogPasteText] = useState("");
  const [showResolved, setShowResolved] = useState(false);

  const openDiagnostics = diagnostics.filter((d) => showResolved || !d.resolved);
  const unresolvedCount = diagnostics.filter((d) => !d.resolved).length;
  const runningServices = services.filter((s) => s.state === "running").length;
  const healthyConns = connections.filter((c) => c.health === "healthy").length;
  const latestCheck = recentChecks[0] ?? null;

  const runDoctor = async () => {
    setRunningDoctor(true);
    try {
      const res = await kovaApi.doctorRun([
        "git",
        "docker",
        "node",
        "pnpm",
        "python3",
        "uv",
        "cargo",
        "go",
        "pandoc",
        "typst",
      ]);
      setDoctor(res);
      pushToast(
        "ok",
        t("cockpit.toastDoctorOk"),
        t("cockpit.toastDoctorDetail", {
          ready: res.toolchains.filter((tc) => tc.available).length,
          total: res.toolchains.length,
        }),
      );
    } catch (err) {
      pushToast(
        "err",
        t("cockpit.toastDoctorFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setRunningDoctor(false);
    }
  };

  const runModuleTaskWithApproval = async (
    label: string,
    moduleId: string,
    taskId: string,
    input: Record<string, unknown> = {},
  ) => {
    setBusyAction(`${moduleId}:${taskId}`);
    try {
      try {
        await kovaApi.moduleRunTask({
          moduleId,
          taskId,
          scope: activeScope,
          input,
        });
      } catch (err) {
        if (err instanceof KovaRpcError && err.isApprovalRequired && err.approvalId) {
          const decision = await waitForApprovalDecision(err.approvalId);
          if (decision !== "approved") {
            pushToast(
              "warn",
              t("cockpit.toastTaskCancelled", { label }),
              t("cockpit.toastApprovalDenied"),
            );
            return;
          }
          await kovaApi.moduleRunTask({
            moduleId,
            taskId,
            scope: activeScope,
            input,
            approvalId: err.approvalId,
          });
        } else {
          throw err;
        }
      }
      await syncSnapshot();
      pushToast("ok", t("cockpit.toastTaskDone", { label }));
    } catch (err) {
      pushToast(
        "err",
        t("cockpit.toastTaskFail", { label }),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusyAction(null);
    }
  };

  const applyRemediation = async (diag: DiagnosticItem, plan: RemediationPlan) => {
    if (plan.action.kind === "openInIde") {
      try {
        await nativeBridge.openInIde(
          plan.action.filePath,
          plan.action.line,
          plan.action.col,
          preferredIde || undefined,
        );
        pushToast(
          "ok",
          t("cockpit.toastIdeOpened"),
          `${plan.action.filePath}${plan.action.line ? `:${plan.action.line}` : ""}`,
        );
      } catch (err) {
        pushToast(
          "err",
          t("cockpit.toastIdeFailed"),
          err instanceof Error ? err.message : String(err),
        );
      }
      return;
    }

    setBusyAction(plan.id);
    try {
      let outcome;
      try {
        outcome = await kovaApi.remediationApply(plan.id);
      } catch (err) {
        if (err instanceof KovaRpcError && err.isApprovalRequired && err.approvalId) {
          const decision = await waitForApprovalDecision(err.approvalId);
          if (decision !== "approved") {
            pushToast("warn", t("cockpit.toastRemCancelled"), t("cockpit.toastRemDenied"));
            return;
          }
          outcome = await kovaApi.remediationApply(plan.id, err.approvalId);
        } else {
          throw err;
        }
      }

      await syncSnapshot();
      pushToast(
        outcome.verified ? "ok" : "warn",
        outcome.resolved
          ? t("cockpit.toastRemFixed", { title: plan.title })
          : t("cockpit.toastRemApplied", { title: plan.title }),
        outcome.output ||
          (outcome.verified
            ? t("cockpit.toastRemVerified")
            : t("cockpit.toastRemStillOpen", { id: diag.id })),
      );
    } catch (err) {
      pushToast(
        "err",
        t("cockpit.toastRemFailed", { tier: plan.tier.toUpperCase() }),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusyAction(null);
    }
  };

  const copyHandoffForMcp = (diag: DiagnosticItem) => {
    const payload = {
      fingerprint: diag.fingerprint,
      severity: diag.severity,
      source: diag.source,
      location: diag.filePath
        ? `${diag.filePath}${diag.line ? `:${diag.line}` : ""}${diag.col ? `:${diag.col}` : ""}`
        : null,
      summary: diag.summary,
      cleanSnippet: diag.cleanSnippet,
      occurrences: diag.count,
      remediations: diag.remediations.map((r) => ({
        tier: r.tier,
        title: r.title,
        previewCommand: r.previewCommand,
      })),
    };
    void navigator.clipboard?.writeText(JSON.stringify(payload, null, 2)).catch(() => {});
    pushToast("ok", t("cockpit.toastCopiedHandoff"));
  };

  const handleDiagnosePastedLog = async () => {
    if (!logPasteText.trim()) return;
    await runModuleTaskWithApproval(
      t("cockpit.diagnoseSnippet"),
      "kova-fullstack",
      "diagnose_output",
      {
        text: logPasteText,
        source: "cockpit-manual",
      },
    );
    setLogPasteText("");
    setLogPasteOpen(false);
  };

  return (
    <div className="section-scroll" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {/* Top KPI Cards */}
      <div style={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(0, 1fr))", gap: 10 }}>
        <div
          className="panel"
          style={{ padding: "11px 13px", cursor: "pointer" }}
          onClick={() => setActiveTab("runtime")}
        >
          <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", justifyContent: "space-between" }}>
            <span>{t("cockpit.kpiServices")}</span>
            <Activity size={13} style={{ color: "var(--accent)" }} />
          </div>
          <div style={{ fontSize: 20, fontWeight: 700, marginTop: 4 }}>
            {runningServices}{" "}
            <span style={{ fontSize: 12, color: "var(--text-muted)", fontWeight: 500 }}>
              {t("cockpit.kpiRunning", { total: services.length })}
            </span>
          </div>
        </div>

        <div
          className="panel"
          style={{ padding: "11px 13px", cursor: "pointer" }}
          onClick={() => setActiveTab("database")}
        >
          <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", justifyContent: "space-between" }}>
            <span>{t("cockpit.kpiConnections")}</span>
            <Database size={13} style={{ color: "var(--info)" }} />
          </div>
          <div style={{ fontSize: 20, fontWeight: 700, marginTop: 4 }}>
            {connections.length}{" "}
            <span style={{ fontSize: 12, color: "var(--text-muted)", fontWeight: 500 }}>
              {t("cockpit.kpiVerified", { count: healthyConns })}
            </span>
          </div>
        </div>

        <div className="panel" style={{ padding: "11px 13px" }}>
          <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", justifyContent: "space-between" }}>
            <span>{t("cockpit.kpiDiagnostics")}</span>
            {unresolvedCount > 0 ? (
              <ShieldAlert size={13} style={{ color: "var(--err)" }} />
            ) : (
              <ShieldCheck size={13} style={{ color: "var(--ok)" }} />
            )}
          </div>
          <div
            style={{
              fontSize: 20,
              fontWeight: 700,
              marginTop: 4,
              color: unresolvedCount > 0 ? "var(--err)" : "var(--ok)",
            }}
          >
            {unresolvedCount}{" "}
            <span style={{ fontSize: 12, color: "var(--text-muted)", fontWeight: 500 }}>
              {t("cockpit.kpiDeduplicated")}
            </span>
          </div>
        </div>

        <div
          className="panel"
          style={{ padding: "11px 13px", cursor: "pointer" }}
          onClick={() => setActiveTab("runtime")}
        >
          <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", justifyContent: "space-between" }}>
            <span>{t("cockpit.kpiLatestCheck")}</span>
            <CheckCircle2
              size={13}
              style={{ color: latestCheck && latestCheck.failed > 0 ? "var(--err)" : "var(--ok)" }}
            />
          </div>
          <div style={{ fontSize: 16, fontWeight: 700, marginTop: 6 }}>
            {latestCheck ? (
              <span>
                <span style={{ color: "var(--ok)" }}>{latestCheck.passed}✓</span>{" "}
                <span style={{ color: latestCheck.failed > 0 ? "var(--err)" : "var(--text-muted)" }}>
                  {latestCheck.failed}✗
                </span>{" "}
                <span style={{ fontSize: 11.5, color: "var(--text-muted)", fontWeight: 400 }}>
                  ({latestCheck.checkId})
                </span>
              </span>
            ) : (
              <span style={{ fontSize: 12.5, color: "var(--text-muted)", fontWeight: 500 }}>
                {t("cockpit.noRunsYet")}
              </span>
            )}
          </div>
        </div>
      </div>

      {/* Quick Control & Doctor Bar */}
      <div className="panel">
        <div className="panel-header">
          <div className="panel-title">
            <Stethoscope size={14} style={{ color: "var(--accent)" }} />
            <span>
              {t("cockpit.doctorHeader")}{" "}
              {activeWorkspace ? `· ${activeWorkspace.name}` : `· ${t("cockpit.globalMode")}`}
            </span>
          </div>
          <div className="ir-toolbar-group">
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={runningDoctor}
              onClick={() => void runDoctor()}
            >
              <Stethoscope size={12} />
              {runningDoctor ? t("cockpit.probing") : t("cockpit.runDoctor")}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              disabled={busyAction !== null}
              onClick={() =>
                void runModuleTaskWithApproval(t("cockpit.portGuard"), "kova-fullstack", "check_ports")
              }
            >
              {t("cockpit.portGuard")}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              disabled={busyAction !== null || !activeWorkspace}
              onClick={() =>
                void runModuleTaskWithApproval(t("cockpit.syncDeps"), "kova-fullstack", "sync_deps", {
                  ecosystem: "auto",
                })
              }
            >
              {t("cockpit.syncDeps")}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              disabled={busyAction !== null || !activeWorkspace}
              onClick={() =>
                void runModuleTaskWithApproval(
                  t("cockpit.lintAutofix"),
                  "kova-fullstack",
                  "autofix_lint",
                  { tool: "auto" },
                )
              }
            >
              {t("cockpit.lintAutofix")}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setLogPasteOpen((o) => !o)}
            >
              {t("cockpit.diagnoseSnippet")}
            </button>
          </div>
        </div>

        {logPasteOpen && (
          <div className="panel-body" style={{ borderBottom: "1px solid var(--border-subtle)" }}>
            <textarea
              className="textarea mono"
              rows={4}
              placeholder={t("cockpit.pastePlaceholder")}
              value={logPasteText}
              onChange={(e) => setLogPasteText(e.target.value)}
            />
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 6, marginTop: 6 }}>
              <button type="button" className="btn btn-xs" onClick={() => setLogPasteOpen(false)}>
                {t("common.cancel")}
              </button>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                disabled={!logPasteText.trim() || busyAction !== null}
                onClick={() => void handleDiagnosePastedLog()}
              >
                <Play size={11} />
                {t("cockpit.extractDiagnostics")}
              </button>
            </div>
          </div>
        )}

        {doctor && (
          <div className="panel-body" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6, fontSize: 12 }}>
              <span className="badge mono">
                {doctor.os}/{doctor.arch}
              </span>
              <span className="badge">{t("cockpit.vaultBadge", { backend: doctor.vaultBackend })}</span>
              <span className="badge">
                {t("cockpit.proxyBadge", { mode: doctor.networkPolicy.proxyMode })}
              </span>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(210px, 1fr))", gap: 7 }}>
              {doctor.toolchains.map((tc) => (
                <div
                  key={tc.tool}
                  style={{
                    padding: "7px 9px",
                    borderRadius: 6,
                    background: "var(--bg-elevated)",
                    border: `1px solid ${tc.available ? "var(--border-subtle)" : "var(--warn-border)"}`,
                    fontSize: 11.5,
                  }}
                >
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <strong className="mono">{tc.tool}</strong>
                    <span className={`badge ${tc.available ? "badge-ok" : "badge-warn"}`}>
                      {tc.available ? t("common.ready") : t("common.missing")}
                    </span>
                  </div>
                  <div
                    className="mono"
                    style={{
                      color: "var(--text-muted)",
                      marginTop: 3,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                    title={tc.version || tc.path || tc.installRemediation?.previewCommand || ""}
                  >
                    {tc.available
                      ? tc.version || tc.path
                      : tc.installRemediation?.previewCommand || t("cockpit.installOnPath")}
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Deduplicated Diagnostics + R1/R2/R3 Remediation Bus */}
      <div className="panel" style={{ flex: 1 }}>
        <div className="panel-header">
          <div className="panel-title">
            <Wrench size={14} style={{ color: "var(--accent)" }} />
            <span>{t("cockpit.remediationHeader")}</span>
            <span className={`badge ${unresolvedCount > 0 ? "badge-err" : "badge-ok"}`}>
              {t("cockpit.openCount", { count: unresolvedCount })}
            </span>
          </div>
          <label
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              fontSize: 12,
              color: "var(--text-secondary)",
            }}
          >
            <input
              type="checkbox"
              checked={showResolved}
              onChange={(e) => setShowResolved(e.target.checked)}
            />
            {t("cockpit.showResolved")}
          </label>
        </div>

        <div className="panel-body" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {openDiagnostics.length === 0 ? (
            <div className="empty-state">
              <ShieldCheck size={28} style={{ color: "var(--ok)" }} />
              <strong>{t("cockpit.allClearTitle")}</strong>
              <span style={{ fontSize: 12 }}>{t("cockpit.allClearDesc")}</span>
            </div>
          ) : (
            openDiagnostics.map((diag) => (
              <div
                key={diag.id}
                style={{
                  padding: 12,
                  borderRadius: 8,
                  background: "var(--bg-elevated)",
                  border: `1px solid ${
                    diag.severity === "error"
                      ? "var(--err-border)"
                      : diag.severity === "warning"
                        ? "var(--warn-border)"
                        : "var(--border-subtle)"
                  }`,
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", gap: 8 }}>
                  <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                    <span
                      className={`badge ${
                        diag.severity === "error"
                          ? "badge-err"
                          : diag.severity === "warning"
                            ? "badge-warn"
                            : "badge-info"
                      }`}
                    >
                      {diag.severity.toUpperCase()}
                    </span>
                    <strong style={{ fontSize: 13 }}>{diag.summary}</strong>
                    <span className="badge mono">{diag.source}</span>
                    {diag.count > 1 && <span className="badge">×{diag.count}</span>}
                  </div>
                  <div className="ir-toolbar-group">
                    {!diag.resolved && (
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={() =>
                          void kovaApi
                            .diagnosticResolve(diag.id)
                            .then(() => syncSnapshot())
                        }
                      >
                        {t("cockpit.markResolved")}
                      </button>
                    )}
                  </div>
                </div>

                {diag.filePath && (
                  <div style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12 }}>
                    <span className="mono" style={{ color: "var(--accent)" }}>
                      {diag.filePath}
                      {diag.line ? `:${diag.line}` : ""}
                      {diag.col ? `:${diag.col}` : ""}
                    </span>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => void previewFileAtLocation(diag.filePath!, diag.line)}
                    >
                      <Eye size={11} />
                      {t("common.preview")}
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() =>
                        void nativeBridge.openInIde(
                          diag.filePath!,
                          diag.line,
                          diag.col,
                          preferredIde || undefined,
                        )
                      }
                    >
                      <ExternalLink size={11} />
                      {t("cockpit.openIde")}
                    </button>
                  </div>
                )}

                {diag.cleanSnippet && (
                  <pre
                    className="mono"
                    style={{
                      margin: 0,
                      padding: "7px 10px",
                      borderRadius: 6,
                      background: "var(--bg-inset)",
                      fontSize: 11.5,
                      color: "var(--text-secondary)",
                      whiteSpace: "pre-wrap",
                      wordBreak: "break-word",
                      maxHeight: 130,
                      overflow: "auto",
                    }}
                  >
                    {diag.cleanSnippet}
                  </pre>
                )}

                <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                  {diag.remediations.map((plan) => (
                    <button
                      key={plan.id}
                      type="button"
                      className={`btn btn-xs ${
                        plan.tier === "r1"
                          ? "btn-primary"
                          : plan.tier === "r2"
                            ? "btn-warn"
                            : ""
                      }`}
                      disabled={busyAction !== null}
                      onClick={() => void applyRemediation(diag, plan)}
                      title={plan.previewCommand || plan.description}
                    >
                      <span className="mono" style={{ fontWeight: 700 }}>
                        {plan.tier.toUpperCase()}
                      </span>
                      <span>{plan.title}</span>
                      {plan.previewCommand && (
                        <code className="mono" style={{ opacity: 0.78, fontSize: 10.5 }}>
                          ({plan.previewCommand.slice(0, 32)})
                        </code>
                      )}
                    </button>
                  ))}

                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => copyHandoffForMcp(diag)}
                    title={t("cockpit.copyForAiTitle")}
                  >
                    <ClipboardCopy size={11} />
                    {t("cockpit.copyForAi")}
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs btn-ghost"
                    onClick={() => setMcpModalOpen(true)}
                  >
                    <Bot size={11} />
                    {t("cockpit.mcpSetup")}
                  </button>
                </div>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
