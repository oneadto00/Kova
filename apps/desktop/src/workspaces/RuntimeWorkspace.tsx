import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  FlaskConical,
  Layers,
  Package,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Square,
  Workflow,
  X,
} from "lucide-react";
import { kovaApi, KovaRpcError } from "../api/daemon";
import { useI18n } from "../i18n";
import { ArtifactListView } from "../render-ir/ArtifactListView";
import { TestReportView } from "../render-ir/TestReportView";
import { TopologyGraphView } from "../render-ir/TopologyGraphView";
import { useKovaStore } from "../state/store";
import type {
  ArtifactRecord,
  LogEntry,
  RenderIr,
  TopologyEdge,
  TopologyNode,
} from "../types/protocol";

export const RuntimeWorkspace: React.FC = () => {
  const {
    activeScope,
    activeWorkspace,
    services,
    checks,
    recentChecks,
    pipelineRuns,
    artifacts,
    preferences,
    syncSnapshot,
    waitForApprovalDecision,
    setQuickPreview,
    setActiveTab,
    pushToast,
  } = useKovaStore();
  const { t, formatTime } = useI18n();

  const [subTab, setSubTab] = useState<"services" | "checks" | "jobs" | "artifacts">("services");
  const [selectedServiceId, setSelectedServiceId] = useState<string | null>(null);
  const [serviceLogs, setServiceLogs] = useState<LogEntry[]>([]);
  const [customTopology, setCustomTopology] = useState<
    Extract<RenderIr, { kind: "topologyGraph" }> | null
  >(null);
  const [busy, setBusy] = useState<string | null>(null);

  const [addSvcOpen, setAddSvcOpen] = useState(false);
  const [svcId, setSvcId] = useState("");
  const [svcName, setSvcName] = useState("");
  const [svcExe, setSvcExe] = useState("");
  const [svcArgs, setSvcArgs] = useState("");
  const [svcPorts, setSvcPorts] = useState("");

  const [addCheckOpen, setAddCheckOpen] = useState(false);
  const [chkId, setChkId] = useState("");
  const [chkName, setChkName] = useState("");
  const [chkExe, setChkExe] = useState("");
  const [chkArgs, setChkArgs] = useState("");

  const [jobName, setJobName] = useState("build-step");
  const [jobExe, setJobExe] = useState("");
  const [jobArgs, setJobArgs] = useState("");

  const [selectedReportId, setSelectedReportId] = useState<string | null>(null);

  useEffect(() => {
    if (!selectedServiceId) {
      setServiceLogs([]);
      return;
    }
    void kovaApi
      .serviceLogs(selectedServiceId, 200, true)
      .then((res) => setServiceLogs(res.logs))
      .catch(() => {});
  }, [selectedServiceId, services]);

  const dagGraph = useMemo(() => {
    if (customTopology && customTopology.nodes.length > 0) {
      const liveMap = new Map(services.map((s) => [s.specId, s]));
      return {
        ...customTopology,
        nodes: customTopology.nodes.map((n) => {
          const live = liveMap.get(n.id);
          return live ? { ...n, status: live.state } : n;
        }),
      };
    }
    const nodes: TopologyNode[] = services.map((s) => ({
      id: s.specId,
      label: s.name,
      kind: s.ports.length > 0 ? `:${s.ports.join(",")}` : "service",
      status: s.state,
    }));
    const edges: TopologyEdge[] = [];
    return {
      kind: "topologyGraph" as const,
      title: t("runtime.dagTitle"),
      nodes,
      edges,
    };
  }, [customTopology, services, t]);

  const handleDiscoverAndRegister = async () => {
    setBusy("register");
    try {
      let res: Record<string, unknown>;
      try {
        res = await kovaApi.moduleRunTask<Record<string, unknown>>({
          moduleId: "kova-fullstack",
          taskId: "register_services",
          scope: activeScope,
          input: { applyBlueprint: true },
        });
      } catch (err) {
        if (err instanceof KovaRpcError && err.isApprovalRequired && err.approvalId) {
          const decision = await waitForApprovalDecision(err.approvalId);
          if (decision !== "approved") return;
          res = await kovaApi.moduleRunTask<Record<string, unknown>>({
            moduleId: "kova-fullstack",
            taskId: "register_services",
            scope: activeScope,
            input: { applyBlueprint: true },
            approvalId: err.approvalId,
          });
        } else {
          throw err;
        }
      }
      if (res.topology && typeof res.topology === "object") {
        setCustomTopology(res.topology as Extract<RenderIr, { kind: "topologyGraph" }>);
      }
      await syncSnapshot();
      pushToast("ok", t("runtime.toastDagRegistered"));
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastDiscoverFailed"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleServiceAction = async (action: "up" | "down", id?: string) => {
    setBusy(`${action}:${id ?? "all"}`);
    try {
      if (action === "up") {
        await kovaApi.serviceUp(id);
        pushToast("ok", id ? t("runtime.toastStartedOne", { id }) : t("runtime.toastStartedAll"));
      } else {
        await kovaApi.serviceDown(id);
        pushToast("ok", id ? t("runtime.toastStoppedOne", { id }) : t("runtime.toastStoppedAll"));
      }
      await syncSnapshot();
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastServiceOpFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRegisterService = async () => {
    if (!svcId.trim() || !svcExe.trim()) return;
    setBusy("add-svc");
    try {
      const args = svcArgs.trim() ? svcArgs.trim().split(/\s+/) : [];
      const ports = svcPorts
        .split(",")
        .map((p) => Number(p.trim()))
        .filter((n) => Number.isInteger(n) && n > 0 && n <= 65535);
      await kovaApi.serviceRegister({
        id: svcId.trim(),
        name: svcName.trim() || svcId.trim(),
        scope: activeScope,
        exe: svcExe.trim(),
        args,
        cwd: activeWorkspace?.rootPath,
        ports,
      });
      setAddSvcOpen(false);
      setSvcId("");
      setSvcName("");
      setSvcExe("");
      setSvcArgs("");
      setSvcPorts("");
      await syncSnapshot();
      pushToast("ok", t("runtime.toastServiceRegistered"));
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastServiceRegFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRegisterCheck = async () => {
    if (!chkId.trim() || !chkExe.trim()) return;
    setBusy("add-chk");
    try {
      await kovaApi.checkRegister({
        id: chkId.trim(),
        name: chkName.trim() || chkId.trim(),
        scope: activeScope,
        exe: chkExe.trim(),
        args: chkArgs.trim() ? chkArgs.trim().split(/\s+/) : [],
        cwd: activeWorkspace?.rootPath,
      });
      setAddCheckOpen(false);
      setChkId("");
      setChkName("");
      setChkExe("");
      setChkArgs("");
      await syncSnapshot();
      pushToast("ok", t("runtime.toastCheckRegistered"));
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastCheckRegFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRunCheck = async (id?: string, failedOnly = false) => {
    setBusy(`chk:${id ?? "all"}`);
    try {
      const res = await kovaApi.checkRun(id, failedOnly);
      if (res.reports[0]) setSelectedReportId(res.reports[0].runId);
      await syncSnapshot();
      pushToast("ok", t("runtime.toastCheckDone", { count: res.reports.length }));
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastCheckFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handleRunQuickJob = async () => {
    if (!jobExe.trim()) return;
    setBusy("job");
    try {
      await kovaApi.jobRun({
        id: `job-${Date.now()}`,
        name: jobName.trim() || "Ad-hoc Job",
        scope: activeScope,
        steps: [
          {
            id: "step-1",
            name: jobName.trim() || jobExe.trim(),
            exe: jobExe.trim(),
            args: jobArgs.trim() ? jobArgs.trim().split(/\s+/) : [],
            cwd: activeWorkspace?.rootPath,
          },
        ],
      });
      await syncSnapshot();
      pushToast("ok", t("runtime.toastJobDone"));
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastJobFail"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(null);
    }
  };

  const handlePreviewArtifact = async (art: ArtifactRecord) => {
    try {
      if (art.mime.startsWith("text/html") || art.mime === "application/pdf") {
        const { previewUrl } = await kovaApi.artifactPreviewUrl(art.id);
        setQuickPreview({
          title: art.path.split(/[\\/]/).pop() || art.id,
          ir: {
            kind: "safeHtml",
            title: art.path.split(/[\\/]/).pop() || art.id,
            previewUrl,
            mime: art.mime,
            sandboxFlags: ["allow-scripts"],
          },
        });
      } else {
        const ir = await kovaApi.modulePreview(art.path, activeScope, art.mime);
        setQuickPreview({ title: art.path.split(/[\\/]/).pop() || art.id, ir });
      }
    } catch (err) {
      pushToast(
        "err",
        t("runtime.toastArtPreviewFail"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  const selectedReport =
    recentChecks.find((r) => r.runId === selectedReportId) ?? recentChecks[0] ?? null;

  return (
    <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
      {/* Sub-navigation bar */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "8px 14px",
          borderBottom: "1px solid var(--border-subtle)",
          background: "var(--bg-surface)",
        }}
      >
        <div className="tab-strip">
          <button
            type="button"
            className={`tab-btn${subTab === "services" ? " active" : ""}`}
            onClick={() => setSubTab("services")}
          >
            <Activity size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("runtime.tabServices", { count: services.length })}
          </button>
          <button
            type="button"
            className={`tab-btn${subTab === "checks" ? " active" : ""}`}
            onClick={() => setSubTab("checks")}
          >
            <FlaskConical size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("runtime.tabChecks", { count: checks.length })}
          </button>
          <button
            type="button"
            className={`tab-btn${subTab === "jobs" ? " active" : ""}`}
            onClick={() => setSubTab("jobs")}
          >
            <Workflow size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("runtime.tabJobs", { count: pipelineRuns.length })}
          </button>
          <button
            type="button"
            className={`tab-btn${subTab === "artifacts" ? " active" : ""}`}
            onClick={() => setSubTab("artifacts")}
          >
            <Package size={12} style={{ marginRight: 4, verticalAlign: -2 }} />
            {t("runtime.tabArtifacts", { count: artifacts.length })}
          </button>
        </div>

        <div className="ir-toolbar-group">
          {subTab === "services" && (
            <>
              <button
                type="button"
                className="btn btn-xs"
                disabled={busy !== null || !activeWorkspace}
                onClick={() => void handleDiscoverAndRegister()}
              >
                <Layers size={12} />
                {t("runtime.discoverDag")}
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => setAddSvcOpen((o) => !o)}
              >
                <Plus size={12} />
                {t("runtime.registerService")}
              </button>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                disabled={busy !== null || services.length === 0}
                onClick={() => void handleServiceAction("up")}
              >
                <Play size={12} />
                {t("runtime.startAll")}
              </button>
              <button
                type="button"
                className="btn btn-xs btn-danger"
                disabled={busy !== null || services.length === 0}
                onClick={() => void handleServiceAction("down")}
              >
                <Square size={12} />
                {t("runtime.stopAll")}
              </button>
            </>
          )}
          {subTab === "checks" && (
            <>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => setAddCheckOpen((o) => !o)}
              >
                <Plus size={12} />
                {t("runtime.registerCheck")}
              </button>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                disabled={busy !== null || checks.length === 0}
                onClick={() => void handleRunCheck()}
              >
                <Play size={12} />
                {t("runtime.runAllChecks")}
              </button>
            </>
          )}
        </div>
      </div>

      <div className="section-scroll" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        {subTab === "services" && (
          <>
            {addSvcOpen && (
              <div className="panel">
                <div className="panel-header">
                  <span className="panel-title">{t("runtime.registerServiceTitle")}</span>
                  <button
                    type="button"
                    className="btn btn-ghost btn-xs"
                    onClick={() => setAddSvcOpen(false)}
                  >
                    <X size={13} />
                  </button>
                </div>
                <div className="panel-body">
                  <div className="form-grid">
                    <div className="form-field">
                      <label className="form-label">{t("runtime.serviceId")}</label>
                      <input
                        className="input mono"
                        placeholder="api-server"
                        value={svcId}
                        onChange={(e) => setSvcId(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.displayName")}</label>
                      <input
                        className="input"
                        placeholder="API Server"
                        value={svcName}
                        onChange={(e) => setSvcName(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.executable")}</label>
                      <input
                        className="input mono"
                        placeholder="node / python3 / cargo / docker"
                        value={svcExe}
                        onChange={(e) => setSvcExe(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.arguments")}</label>
                      <input
                        className="input mono"
                        placeholder="server.js --port 8080"
                        value={svcArgs}
                        onChange={(e) => setSvcArgs(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.declaredPorts")}</label>
                      <input
                        className="input mono"
                        placeholder="8080, 9090"
                        value={svcPorts}
                        onChange={(e) => setSvcPorts(e.target.value)}
                      />
                    </div>
                    <div className="form-field" style={{ justifyContent: "flex-end" }}>
                      <button
                        type="button"
                        className="btn btn-primary"
                        disabled={!svcId.trim() || !svcExe.trim() || busy !== null}
                        onClick={() => void handleRegisterService()}
                      >
                        {t("runtime.registerService")}
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            )}

            <TopologyGraphView
              title={dagGraph.title}
              nodes={dagGraph.nodes}
              edges={dagGraph.edges}
              onSelectNode={(node) => setSelectedServiceId(node.id)}
            />

            <div style={{ display: "grid", gridTemplateColumns: "minmax(340px, 1fr) minmax(360px, 1.2fr)", gap: 12 }}>
              <div className="panel">
                <div className="panel-header">
                  <span className="panel-title">{t("runtime.registeredServicesTitle")}</span>
                </div>
                <div className="panel-body" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                  {services.length === 0 ? (
                    <div className="empty-state">{t("runtime.noServices")}</div>
                  ) : (
                    services.map((svc) => {
                      const isRunning = svc.state === "running" || svc.state === "starting";
                      const selected = selectedServiceId === svc.specId;
                      return (
                        <div
                          key={svc.specId}
                          onClick={() => setSelectedServiceId(svc.specId)}
                          style={{
                            padding: 10,
                            borderRadius: 7,
                            cursor: "pointer",
                            background: selected ? "var(--accent-soft)" : "var(--bg-elevated)",
                            border: `1px solid ${selected ? "var(--accent-border)" : "var(--border-subtle)"}`,
                            display: "flex",
                            flexDirection: "column",
                            gap: 6,
                          }}
                        >
                          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 6 }}>
                            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                              <span
                                className={`status-dot ${
                                  svc.state === "running"
                                    ? "ok"
                                    : svc.state === "failed"
                                      ? "err"
                                      : svc.state === "starting"
                                        ? "warn"
                                        : "muted"
                                }`}
                              />
                              <strong>{svc.name}</strong>
                              <span className="badge mono">{svc.state}</span>
                              {svc.pid && <span className="badge mono">PID {svc.pid}</span>}
                            </div>
                            <div className="ir-toolbar-group">
                              {isRunning ? (
                                <button
                                  type="button"
                                  className="btn btn-xs btn-danger"
                                  disabled={busy !== null}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleServiceAction("down", svc.specId);
                                  }}
                                >
                                  <Square size={11} />
                                  {t("common.stop")}
                                </button>
                              ) : (
                                <button
                                  type="button"
                                  className="btn btn-xs btn-primary"
                                  disabled={busy !== null}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleServiceAction("up", svc.specId);
                                  }}
                                >
                                  <Play size={11} />
                                  {t("common.start")}
                                </button>
                              )}
                            </div>
                          </div>

                          <div style={{ display: "flex", flexWrap: "wrap", gap: 5, fontSize: 11.5 }}>
                            {svc.ports.map((p) => (
                              <span key={p} className="badge mono">
                                :{p}
                              </span>
                            ))}
                            <span className="badge">
                              {t("runtime.healthLabel", { health: svc.health })}
                            </span>
                          </div>

                          {svc.portConflicts.length > 0 && (
                            <div
                              style={{
                                display: "flex",
                                alignItems: "center",
                                gap: 6,
                                color: "var(--warn)",
                                fontSize: 11.5,
                              }}
                            >
                              <AlertTriangle size={12} />
                              <span>
                                {t("runtime.portConflict")}{" "}
                                {svc.portConflicts
                                  .map((c) => `:${c.port} (${c.processName ?? "pid"} ${c.pid ?? ""})`)
                                  .join(", ")}
                              </span>
                            </div>
                          )}

                          {svc.lastError && (
                            <div className="mono" style={{ fontSize: 11.5, color: "var(--err)" }}>
                              {svc.lastError}
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              </div>

              <div className="panel" style={{ display: "flex", flexDirection: "column" }}>
                <div className="panel-header">
                  <span className="panel-title">
                    {t("runtime.serviceLogsTitle")}{" "}
                    {selectedServiceId ? `· ${selectedServiceId}` : ""}
                  </span>
                  {selectedServiceId && (
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() =>
                        void kovaApi
                          .serviceLogs(selectedServiceId, 200, true)
                          .then((res) => setServiceLogs(res.logs))
                      }
                    >
                      <RefreshCw size={11} />
                      {t("common.refresh")}
                    </button>
                  )}
                </div>
                <div
                  className="mono"
                  style={{
                    flex: 1,
                    minHeight: 220,
                    maxHeight: 380,
                    overflow: "auto",
                    padding: 10,
                    background: "var(--bg-inset)",
                    fontSize: 11.5,
                    lineHeight: 1.55,
                  }}
                >
                  {!selectedServiceId ? (
                    <div style={{ color: "var(--text-muted)" }}>{t("runtime.selectServiceLogs")}</div>
                  ) : serviceLogs.length === 0 ? (
                    <div style={{ color: "var(--text-muted)" }}>
                      {t("runtime.noServiceLogs", { id: selectedServiceId })}
                    </div>
                  ) : (
                    serviceLogs.map((l) => (
                      <div key={l.seq}>
                        <span style={{ color: "var(--text-muted)" }}>
                          {formatTime(l.timestampMs, preferences.timeFormat)}{" "}
                        </span>
                        <span
                          style={{
                            color: l.level === "error" ? "var(--err)" : "var(--text-primary)",
                            whiteSpace: "pre-wrap",
                          }}
                        >
                          {l.message}
                        </span>
                      </div>
                    ))
                  )}
                </div>
              </div>
            </div>
          </>
        )}

        {subTab === "checks" && (
          <>
            {addCheckOpen && (
              <div className="panel">
                <div className="panel-header">
                  <span className="panel-title">{t("runtime.registerCheckTitle")}</span>
                  <button
                    type="button"
                    className="btn btn-ghost btn-xs"
                    onClick={() => setAddCheckOpen(false)}
                  >
                    <X size={13} />
                  </button>
                </div>
                <div className="panel-body">
                  <div className="form-grid">
                    <div className="form-field">
                      <label className="form-label">{t("runtime.checkId")}</label>
                      <input
                        className="input mono"
                        placeholder="cargo-test"
                        value={chkId}
                        onChange={(e) => setChkId(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.checkName")}</label>
                      <input
                        className="input"
                        placeholder="Workspace Unit Tests"
                        value={chkName}
                        onChange={(e) => setChkName(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.executable")}</label>
                      <input
                        className="input mono"
                        placeholder="cargo / npm / pytest"
                        value={chkExe}
                        onChange={(e) => setChkExe(e.target.value)}
                      />
                    </div>
                    <div className="form-field">
                      <label className="form-label">{t("runtime.checkArgs")}</label>
                      <input
                        className="input mono"
                        placeholder="test --workspace"
                        value={chkArgs}
                        onChange={(e) => setChkArgs(e.target.value)}
                      />
                    </div>
                  </div>
                  <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 10 }}>
                    <button
                      type="button"
                      className="btn btn-primary btn-xs"
                      disabled={!chkId.trim() || !chkExe.trim()}
                      onClick={() => void handleRegisterCheck()}
                    >
                      {t("runtime.saveCheck")}
                    </button>
                  </div>
                </div>
              </div>
            )}

            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              {checks.map((c) => (
                <div
                  key={c.id}
                  className="panel"
                  style={{ padding: "8px 12px", display: "flex", alignItems: "center", gap: 10 }}
                >
                  <div>
                    <div style={{ fontWeight: 600 }}>{c.name}</div>
                    <div className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {c.exe} {(c.args ?? []).join(" ")}
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    disabled={busy !== null}
                    onClick={() => void handleRunCheck(c.id, false)}
                  >
                    <Play size={11} />
                    {t("common.run")}
                  </button>
                </div>
              ))}
            </div>

            {selectedReport ? (
              <TestReportView
                report={selectedReport}
                onRerunFailed={(checkId) => void handleRunCheck(checkId, true)}
              />
            ) : (
              <div className="panel">
                <div className="empty-state">{t("runtime.noCheckReports")}</div>
              </div>
            )}
          </>
        )}

        {subTab === "jobs" && (
          <>
            <div className="panel">
              <div className="panel-header">
                <span className="panel-title">{t("runtime.quickJobTitle")}</span>
              </div>
              <div className="panel-body">
                <div style={{ display: "grid", gridTemplateColumns: "160px 180px 1fr auto", gap: 8 }}>
                  <input
                    className="input"
                    placeholder={t("runtime.stepNamePlaceholder")}
                    value={jobName}
                    onChange={(e) => setJobName(e.target.value)}
                  />
                  <input
                    className="input mono"
                    placeholder={t("runtime.jobExePlaceholder")}
                    value={jobExe}
                    onChange={(e) => setJobExe(e.target.value)}
                  />
                  <input
                    className="input mono"
                    placeholder={t("runtime.jobArgsPlaceholder")}
                    value={jobArgs}
                    onChange={(e) => setJobArgs(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!jobExe.trim() || busy !== null}
                    onClick={() => void handleRunQuickJob()}
                  >
                    <Play size={12} />
                    {t("runtime.runJob")}
                  </button>
                </div>
              </div>
            </div>

            {pipelineRuns.length === 0 ? (
              <div className="panel">
                <div className="empty-state">{t("runtime.noPipelineRuns")}</div>
              </div>
            ) : (
              pipelineRuns.map((run) => (
                <div key={run.runId} className="panel">
                  <div className="panel-header">
                    <div className="panel-title">
                      <span className="mono">{run.specId}</span>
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
                    {run.status === "running" && (
                      <button
                        type="button"
                        className="btn btn-xs btn-danger"
                        onClick={() => void kovaApi.jobCancel(run.runId).then(() => syncSnapshot())}
                      >
                        {t("common.cancel")}
                      </button>
                    )}
                  </div>
                  <div className="panel-body" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {run.steps.map((step) => (
                      <div
                        key={step.stepId}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          padding: "6px 9px",
                          borderRadius: 6,
                          background: "var(--bg-elevated)",
                        }}
                      >
                        <div className="ir-toolbar-group">
                          <strong className="mono">{step.stepId}</strong>
                          <span className="badge">{step.status}</span>
                          {step.exitCode !== undefined && (
                            <span className="badge mono">
                              {t("runtime.exitCode", { code: step.exitCode })}
                            </span>
                          )}
                          {step.error && (
                            <span style={{ color: "var(--err)", fontSize: 11.5 }}>{step.error}</span>
                          )}
                        </div>
                        {step.status === "failed" && (
                          <button
                            type="button"
                            className="btn btn-xs btn-warn"
                            onClick={() =>
                              void kovaApi
                                .jobRetryStep(run.runId, step.stepId)
                                .then(() => syncSnapshot())
                            }
                          >
                            <RotateCcw size={11} />
                            {t("runtime.retryStep")}
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                </div>
              ))
            )}
          </>
        )}

        {subTab === "artifacts" && (
          <ArtifactListView
            title={t("runtime.artifactRegistryTitle")}
            artifacts={artifacts}
            onPreviewArtifact={(art) => void handlePreviewArtifact(art)}
            onConvertArtifact={() => setActiveTab("git")}
          />
        )}
      </div>
    </div>
  );
};
