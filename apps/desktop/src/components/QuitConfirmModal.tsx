import React, { useState } from "react";
import { Activity, Database, Power, TerminalSquare, X } from "lucide-react";
import { nativeBridge } from "../api/daemon";
import { useI18n } from "../i18n";
import { useKovaStore } from "../state/store";

export const QuitConfirmModal: React.FC = () => {
  const { quitModalOpen, setQuitModalOpen, services, ptys, connections, daemonStatus, pushToast } =
    useKovaStore();
  const { t } = useI18n();
  const [quitting, setQuitting] = useState(false);

  if (!quitModalOpen) return null;

  const activeServices = services.filter((s) => s.state === "running" || s.state === "starting");
  const activePtys = ptys.filter((p) => p.running);

  const handleCloseWindowOnly = async () => {
    try {
      await nativeBridge.closeWindowKeepDaemon();
    } catch {
      setQuitModalOpen(false);
    }
  };

  const handleStopAndQuit = async () => {
    setQuitting(true);
    try {
      await nativeBridge.quitKovaAndDaemon();
    } catch (err) {
      setQuitting(false);
      pushToast(
        "err",
        t("quit.shutdownFailed"),
        err instanceof Error ? err.message : String(err),
      );
    }
  };

  return (
    <div className="modal-backdrop trusted-layer" onClick={() => !quitting && setQuitModalOpen(false)}>
      <div className="modal-card" style={{ maxWidth: 520 }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="panel-title">
            <Power size={15} style={{ color: "var(--warn)" }} />
            <span>
              {t("quit.title", {
                daemon: daemonStatus ? `PID ${daemonStatus.pid}` : "kovad",
              })}
            </span>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-icon"
            disabled={quitting}
            onClick={() => setQuitModalOpen(false)}
          >
            <X size={15} />
          </button>
        </div>

        <div className="modal-body">
          <p style={{ margin: 0, color: "var(--text-secondary)" }}>{t("quit.description")}</p>

          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 8,
              padding: 10,
              borderRadius: 6,
              background: "var(--bg-elevated)",
              border: "1px solid var(--border-subtle)",
              fontSize: 12,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <Activity size={13} style={{ color: "var(--ok)" }} />
                {t("quit.runningServices")}
              </span>
              <span className="badge">{activeServices.length}</span>
            </div>
            {activeServices.length > 0 && (
              <div className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)", paddingLeft: 19 }}>
                {activeServices.map((s) => `${s.name} (pid ${s.pid ?? "?"})`).join(", ")}
              </div>
            )}

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <TerminalSquare size={13} style={{ color: "var(--info)" }} />
                {t("quit.activeTerminals")}
              </span>
              <span className="badge">{activePtys.length}</span>
            </div>
            {activePtys.length > 0 && (
              <div className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)", paddingLeft: 19 }}>
                {activePtys.map((p) => p.title).join(", ")}
              </div>
            )}

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <Database size={13} style={{ color: "var(--accent)" }} />
                {t("quit.registeredConnections")}
              </span>
              <span className="badge">{connections.length}</span>
            </div>
          </div>
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="btn"
            disabled={quitting}
            onClick={() => setQuitModalOpen(false)}
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="btn"
            disabled={quitting}
            onClick={() => void handleCloseWindowOnly()}
          >
            {t("quit.closeKeepDaemon")}
          </button>
          <button
            type="button"
            className="btn btn-danger"
            disabled={quitting}
            onClick={() => void handleStopAndQuit()}
          >
            {quitting ? t("quit.stopping") : t("quit.stopAndQuit")}
          </button>
        </div>
      </div>
    </div>
  );
};
