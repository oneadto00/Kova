import React, { useEffect, useState } from "react";
import { AlertOctagon, Bot, ShieldAlert, Terminal } from "lucide-react";
import { useI18n } from "../i18n";
import { useKovaStore } from "../state/store";

export const TrustedApprovalModal: React.FC = () => {
  const { pendingApprovals, decideApproval, pushToast } = useKovaStore();
  const { t, envBannerTag, riskLabel, clientLabel } = useI18n();
  const [confirmInput, setConfirmInput] = useState("");
  const [busy, setBusy] = useState(false);

  const current = pendingApprovals[0] ?? null;

  useEffect(() => {
    setConfirmInput("");
    setBusy(false);
  }, [current?.approvalId]);

  if (!current) return null;

  const isProdOrStaging = current.envTier === "prod" || current.envTier === "staging";
  const needsStrongConfirm = isProdOrStaging && current.risk === "destructive";
  const confirmExpected = current.target;
  const canApprove =
    !busy && (!needsStrongConfirm || confirmInput.trim() === confirmExpected);

  const handleDecision = async (approve: boolean) => {
    setBusy(true);
    try {
      await decideApproval(current.approvalId, approve);
    } catch (err) {
      pushToast(
        "err",
        t("approval.submitFailed"),
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="modal-backdrop trusted-layer"
      role="dialog"
      aria-modal="true"
      aria-label={t("approval.ariaLabel")}
      data-testid="trusted-approval-modal"
    >
      <div
        className="modal-card"
        style={{
          maxWidth: 580,
          border:
            current.envTier === "prod" || current.risk === "destructive"
              ? "2px solid var(--err-strong)"
              : "1px solid var(--warn-border)",
        }}
      >
        <div
          className="modal-header"
          style={{
            background:
              current.envTier === "prod" || current.risk === "destructive"
                ? "var(--env-prod-bg)"
                : "var(--warn-soft)",
          }}
        >
          <div className="panel-title" style={{ gap: 8 }}>
            {current.risk === "destructive" ? (
              <AlertOctagon size={17} style={{ color: "var(--err)" }} />
            ) : (
              <ShieldAlert size={17} style={{ color: "var(--warn)" }} />
            )}
            <span>{t("approval.title")}</span>
            {pendingApprovals.length > 1 && (
              <span className="badge badge-err">
                {t("approval.queueBadge", { total: pendingApprovals.length })}
              </span>
            )}
          </div>
          <span className={`badge badge-env-${current.envTier}`}>
            {envBannerTag(current.envTier)}
          </span>
        </div>

        <div className="modal-body">
          {current.callerClientKind === "mcpAgent" && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                padding: "8px 10px",
                borderRadius: 6,
                background: "var(--info-soft)",
                border: "1px solid var(--info-border)",
                color: "var(--info)",
                fontSize: 12,
              }}
            >
              <Bot size={15} />
              <span>{t("approval.mcpBanner")}</span>
            </div>
          )}

          <div style={{ fontSize: 13.5, fontWeight: 600 }}>{current.summary}</div>

          <div
            style={{
              display: "grid",
              gridTemplateColumns: "110px 1fr",
              gap: "6px 10px",
              fontSize: 12,
              padding: 10,
              borderRadius: 6,
              background: "var(--bg-elevated)",
              border: "1px solid var(--border-subtle)",
            }}
          >
            <span style={{ color: "var(--text-muted)" }}>{t("approval.fieldAction")}</span>
            <span className="mono">{current.action}</span>
            <span style={{ color: "var(--text-muted)" }}>{t("approval.fieldTarget")}</span>
            <span className="mono" style={{ fontWeight: 600 }}>
              {current.target}
            </span>
            <span style={{ color: "var(--text-muted)" }}>{t("approval.fieldCaller")}</span>
            <span>{clientLabel(current.callerClientKind)}</span>
            <span style={{ color: "var(--text-muted)" }}>{t("approval.fieldRisk")}</span>
            <span>
              <span
                className={`badge ${
                  current.risk === "destructive" ? "badge-err" : "badge-warn"
                }`}
              >
                {riskLabel(current.risk)}
              </span>
            </span>
            <span style={{ color: "var(--text-muted)" }}>{t("approval.fieldDigest")}</span>
            <span className="mono" style={{ fontSize: 11, color: "var(--text-secondary)" }}>
              {current.intentDigest.slice(0, 24)}…
            </span>
          </div>

          {current.previewCommand && (
            <div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                  fontSize: 11.5,
                  fontWeight: 600,
                  color: "var(--text-secondary)",
                  marginBottom: 4,
                }}
              >
                <Terminal size={12} />
                {t("approval.previewCommand")}
              </div>
              <pre
                className="mono"
                style={{
                  margin: 0,
                  padding: 10,
                  borderRadius: 6,
                  background: "var(--bg-inset)",
                  border: "1px solid var(--border-default)",
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                  maxHeight: 160,
                  overflow: "auto",
                  fontSize: 12,
                }}
              >
                {current.previewCommand}
              </pre>
            </div>
          )}

          {needsStrongConfirm && (
            <div className="form-field">
              <label className="form-label" style={{ color: "var(--err)" }}>
                {t("approval.strongConfirmPrompt", { env: envBannerTag(current.envTier) })}{" "}
                <code className="mono">{confirmExpected}</code> {t("approval.strongConfirmSuffix")}
              </label>
              <input
                type="text"
                className="input mono"
                value={confirmInput}
                onChange={(e) => setConfirmInput(e.target.value)}
                placeholder={confirmExpected}
                autoFocus
              />
            </div>
          )}
        </div>

        <div className="modal-footer">
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() => void handleDecision(false)}
          >
            {t("approval.deny")}
          </button>
          <button
            type="button"
            className={`btn ${current.risk === "destructive" ? "btn-danger" : "btn-primary"}`}
            disabled={!canApprove}
            onClick={() => void handleDecision(true)}
          >
            {busy ? t("approval.submitting") : t("approval.approve")}
          </button>
        </div>
      </div>
    </div>
  );
};
